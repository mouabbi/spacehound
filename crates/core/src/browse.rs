//! Looking inside folders, finding where their space really is, and acting on
//! one item: show it in Explorer, move it to the Recycle Bin, or delete it.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::SystemTime;

use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::apps::{holds_app_refusal, holds_apps_refusal, installed_refusal, installer_cache_refusal, is_installer_cache};
use crate::categories::CategoryId;
use crate::classify::{Usage, UsageKind, is_whole};
use crate::launches::{self, Launch};
use crate::layout::Layout;
use crate::paths::{at_or_inside, inside, is_odd_form, key};
use crate::recycle;
use crate::scan::{Item, dir_size, modified_ms};
use crate::sys::{self, file_bytes, is_link};
use crate::{t, tn};

/// What is known about a folder measured so far: its size, when a culprit
/// search measured it, and the newest change inside it (see
/// [`crate::scan::Measure::newest`]), from the scan, a listing or a culprit
/// search. Opening a folder measured on the way to a culprit is then
/// instant, and dating a folder costs nothing.
#[derive(Clone, Copy, Debug, Default)]
struct Measured {
    size: Option<u64>,
    /// Some(None) for a measured folder with nothing dated inside.
    newest: Option<Option<i64>>,
    /// Only learned on the way to a culprit: the first to go when the cache is full.
    walked: bool,
}

/// One map for both, so each folder's path is kept once. Bounded: a culprit
/// search in a big folder measures tens of thousands of folders, and only
/// the big ones near the top are worth remembering.
static MEASURED: LazyLock<Mutex<HashMap<String, Measured>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

/// At most this many folders are remembered (a few MB at most).
const CACHE_CAP: usize = 10_000;
/// A culprit search remembers folders at least this big, and every folder
/// in its first levels whatever its size.
const CACHE_MIN_BYTES: u64 = 1_000_000;
const CACHE_ALL_LEVELS: usize = 2;

/// Adds to what is known about a folder. Folders the scan or a listing
/// measured are kept over those only met on the way to a culprit; when the
/// cache is full of those, nothing more is added.
fn store(map: &mut HashMap<String, Measured>, key: String, walked: bool, update: impl FnOnce(&mut Measured)) {
    if let Some(entry) = map.get_mut(&key) {
        update(entry);
        entry.walked &= walked;
        return;
    }
    if map.len() >= CACHE_CAP {
        if walked {
            return;
        }
        map.retain(|_, m| !m.walked);
        if map.len() >= CACHE_CAP {
            return;
        }
    }
    let mut entry = Measured { walked, ..Measured::default() };
    update(&mut entry);
    map.insert(key, entry);
}

/// Drops remembered sizes and dates for a path, everything inside it, and every folder above it.
pub fn forget_sizes(path: &Path) {
    let target = key(path);
    if let Ok(mut measured) = MEASURED.lock() {
        measured.retain(|k, _| !(at_or_inside(k, &target) || at_or_inside(&target, k)));
    }
}

pub fn forget_all_sizes() {
    if let Ok(mut measured) = MEASURED.lock() {
        measured.clear();
    }
}

fn known_size(path: &Path) -> Option<u64> {
    MEASURED.lock().ok()?.get(&key(path))?.size
}

/// Remembers the newest change inside a folder that was just measured.
pub fn remember_newest(path: &Path, newest: Option<i64>) {
    if let Ok(mut measured) = MEASURED.lock() {
        store(&mut measured, key(path), false, |m| m.newest = Some(newest));
    }
}

/// The newest change inside a folder: Some(None) when it was measured and
/// holds nothing dated, None when it was not measured yet.
fn known_newest(path: &Path) -> Option<Option<i64>> {
    MEASURED.lock().ok()?.get(&key(path))?.newest
}

// ---- listing a folder ---------------------------------------------------------

#[derive(Clone, Debug, Default)]
pub struct Listing {
    /// Largest first.
    pub items: Vec<Item>,
    pub done: bool,
}

/// A folder being measured on background threads.
#[derive(Clone)]
pub struct ListHandle {
    shared: Arc<Mutex<Listing>>,
    version: Arc<AtomicU64>,
    cancel: Arc<AtomicBool>,
}

impl ListHandle {
    pub fn version(&self) -> u64 {
        self.version.load(Ordering::Acquire)
    }

    pub fn get(&self) -> Listing {
        self.shared.lock().map(|l| l.clone()).unwrap_or_default()
    }

    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }

    fn update(&self, change: impl FnOnce(&mut Listing)) {
        if let Ok(mut listing) = self.shared.lock() {
            change(&mut listing);
            listing.items.sort_by_key(|item| std::cmp::Reverse(item.size));
        }
        self.version.fetch_add(1, Ordering::Release);
    }
}

/// Measures everything directly inside a folder: loose files at once,
/// subfolders a few at a time, the list growing as each one finishes.
pub fn list_folder(path: &Path) -> ListHandle {
    let handle = ListHandle {
        shared: Arc::new(Mutex::new(Listing::default())),
        version: Arc::new(AtomicU64::new(1)),
        cancel: Arc::new(AtomicBool::new(false)),
    };
    let worker = handle.clone();
    let path = path.to_path_buf();
    std::thread::spawn(move || {
        let Ok(entries) = fs::read_dir(&path) else {
            worker.update(|l| l.done = true);
            return;
        };
        let mut files = Vec::new();
        let mut folders = Vec::new();
        for entry in entries.flatten() {
            let Ok(md) = entry.metadata() else { continue };
            if is_link(&md) {
                continue;
            }
            if md.is_dir() {
                folders.push(entry.path());
            } else {
                files.push(Item { path: entry.path(), size: file_bytes(&md), dir: false });
            }
        }
        let no_folders = folders.is_empty();
        worker.update(|l| {
            l.items = files;
            l.done = no_folders;
        });
        folders.par_iter().for_each(|folder| {
            if worker.cancel.load(Ordering::Relaxed) {
                return;
            }
            let size = match (known_size(folder), known_newest(folder)) {
                (Some(size), Some(_)) => size,
                _ => {
                    let measure = dir_size(folder, &worker.cancel);
                    if !worker.cancel.load(Ordering::Relaxed) {
                        remember_newest(folder, measure.newest);
                    }
                    measure.bytes
                }
            };
            if worker.cancel.load(Ordering::Relaxed) {
                return;
            }
            worker.update(|l| l.items.push(Item { path: folder.clone(), size, dir: true }));
        });
        worker.update(|l| l.done = true);
    });
    handle
}

// ---- culprits -------------------------------------------------------------------

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Culprit {
    /// Folders, then maybe one file, each holding most of the one before it.
    /// Empty when the space is spread out.
    pub chain: Vec<Item>,
    /// The biggest things directly inside, for when no single one dominates.
    pub top: Vec<Item>,
}

/// A child holding at least this share of its parent is "where the space is".
const DOMINANT: f64 = 0.5;
const DEPTH: usize = 12;

struct Node {
    path: PathBuf,
    size: u64,
    newest: Option<i64>,
    kids: Vec<Node>,
    biggest_file: Option<Item>,
}

fn walk(path: &Path, depth: usize, cancel: &AtomicBool) -> Node {
    let mut node = Node { path: path.to_path_buf(), size: 0, newest: None, kids: Vec::new(), biggest_file: None };
    let Ok(entries) = fs::read_dir(path) else { return node };
    let mut folders = Vec::new();
    for entry in entries.flatten() {
        if cancel.load(Ordering::Relaxed) {
            return node;
        }
        let Ok(md) = entry.metadata() else { continue };
        if is_link(&md) {
            continue;
        }
        node.newest = node.newest.max(modified_ms(&md));
        if md.is_dir() {
            folders.push(entry.path());
        } else {
            let bytes = file_bytes(&md);
            node.size += bytes;
            if node.biggest_file.as_ref().is_none_or(|b| bytes > b.size) {
                node.biggest_file = Some(Item { path: entry.path(), size: bytes, dir: false });
            }
        }
    }
    if depth >= DEPTH {
        for measure in folders.par_iter().map(|f| dir_size(f, cancel)).collect::<Vec<_>>() {
            node.size += measure.bytes;
            node.newest = node.newest.max(measure.newest);
        }
        return node;
    }
    // Something that is one unit to you (node_modules, a build cache) is
    // measured whole, as the culprit stops there: none of the thousands of
    // folders inside it is kept in the tree or remembered.
    node.kids = folders.par_iter().map(|f| if is_whole(f) { whole(f, cancel) } else { walk(f, depth + 1, cancel) }).collect();
    node.size += node.kids.iter().map(|k| k.size).sum::<u64>();
    node.newest = node.kids.iter().map(|k| k.newest).fold(node.newest, Option::max);
    node
}

/// A folder measured as one leaf of the tree.
fn whole(path: &Path, cancel: &AtomicBool) -> Node {
    let measure = dir_size(path, cancel);
    Node { path: path.to_path_buf(), size: measure.bytes, newest: measure.newest, kids: Vec::new(), biggest_file: None }
}

/// Remembers the folders of a culprit search worth remembering: all of its
/// first levels, and below them only folders of a megabyte or more.
fn remember(node: &Node, depth: usize, measured: &mut HashMap<String, Measured>) {
    if depth > CACHE_ALL_LEVELS && node.size < CACHE_MIN_BYTES {
        // Everything inside is smaller still.
        return;
    }
    store(measured, key(&node.path), true, |m| {
        m.size = Some(node.size);
        m.newest = Some(node.newest);
    });
    for kid in &node.kids {
        remember(kid, depth + 1, measured);
    }
}

/// Finds where the space inside a folder actually is: measures every
/// subfolder once, then follows the biggest child down for as long as it
/// holds most of its parent. Stops at things that are one unit to you, like
/// node_modules, and ends at a single file when one file is most of a folder.
pub fn find_culprit(path: &Path, cancel: &AtomicBool) -> Culprit {
    let tree = walk(path, 0, cancel);
    if !cancel.load(Ordering::Relaxed)
        && let Ok(mut measured) = MEASURED.lock()
    {
        remember(&tree, 0, &mut measured);
    }

    let mut chain = Vec::new();
    let mut current = &tree;
    let mut stopped_at_whole = false;
    while let Some(best) = current.kids.iter().max_by_key(|k| k.size) {
        if (best.size as f64) < current.size as f64 * DOMINANT || best.size == 0 {
            break;
        }
        chain.push(Item { path: best.path.clone(), size: best.size, dir: true });
        current = best;
        if is_whole(&best.path) {
            stopped_at_whole = true;
            break;
        }
    }
    // A single huge file at the bottom (a video, a disk image) is the real answer.
    if !stopped_at_whole
        && let Some(file) = &current.biggest_file
        && file.size as f64 >= current.size as f64 * DOMINANT
        && file.size > 0
    {
        chain.push(file.clone());
    }

    let mut top: Vec<Item> = tree.kids.iter().map(|k| Item { path: k.path.clone(), size: k.size, dir: true }).collect();
    top.extend(loose_files(path));
    top.sort_by_key(|item| std::cmp::Reverse(item.size));
    top.truncate(3);
    Culprit { chain, top }
}

fn loose_files(path: &Path) -> Vec<Item> {
    let Ok(entries) = fs::read_dir(path) else { return Vec::new() };
    entries
        .flatten()
        .filter_map(|entry| {
            let md = entry.metadata().ok()?;
            (!md.is_dir() && !is_link(&md)).then(|| Item { path: entry.path(), size: file_bytes(&md), dir: false })
        })
        .collect()
}

// ---- when things were last used ------------------------------------------------

fn millis(time: SystemTime) -> Option<i64> {
    time.duration_since(SystemTime::UNIX_EPOCH).ok().map(|d| d.as_millis() as i64)
}

/// What this PC records about when things were used.
#[derive(Clone, Debug, Default)]
pub struct UsageFacts {
    /// True when Windows updates last-access times, so a file's access time
    /// says when it was last opened. Off on most PCs since Windows 10 1803.
    pub access_times: bool,
    /// When this account last started each program.
    pub launches: Arc<Vec<Launch>>,
}

impl UsageFacts {
    pub fn current() -> UsageFacts {
        UsageFacts { access_times: access_times_recorded(), launches: launches::recent() }
    }
}

/// True when Windows records when files are opened. When false, a file's
/// date is only ever "changed", never "opened"; each date says which it is.
pub fn access_times_recorded() -> bool {
    sys::access_times_updated()
}

/// When each item was last used, as far as this PC can tell:
/// - a file: when it was opened, if Windows records that and it was opened
///   since it last changed; otherwise when it last changed;
/// - a folder: the newest change of anything inside it, or when a program
///   inside it was last started if that is later. Its own access time says
///   nothing, as measuring reads it. Until it has been measured only its own
///   modified time is known, which is marked as such.
pub fn usage(paths: &[PathBuf]) -> HashMap<PathBuf, Usage> {
    usage_with(paths, &UsageFacts::current())
}

/// [`usage`] with what the PC records given.
pub fn usage_with(paths: &[PathBuf], facts: &UsageFacts) -> HashMap<PathBuf, Usage> {
    paths.iter().filter_map(|path| Some((path.clone(), usage_of(path, facts)?))).collect()
}

fn usage_of(path: &Path, facts: &UsageFacts) -> Option<Usage> {
    let md = fs::symlink_metadata(path).ok()?;
    let changed = modified_ms(&md)?;
    if !md.is_dir() || is_link(&md) {
        let accessed = md.accessed().ok().and_then(millis).unwrap_or(0);
        let opened = facts.access_times && !md.is_dir() && accessed > changed + 60_000;
        return Some(if opened {
            Usage { at: accessed, kind: UsageKind::Opened }
        } else {
            Usage { at: changed, kind: UsageKind::Changed }
        });
    }
    let used = match known_newest(path) {
        Some(newest) => Usage { at: newest.map_or(changed, |n| n.max(changed)), kind: UsageKind::Changed },
        None => Usage { at: changed, kind: UsageKind::FolderOnly },
    };
    let folder = key(path);
    let ran = facts.launches.iter().filter(|l| inside(&l.exe, &folder)).map(|l| l.at).max();
    Some(match ran {
        Some(at) if at > used.at => Usage { at, kind: UsageKind::AppOpened },
        _ => used,
    })
}

// ---- acting on one item -------------------------------------------------------

/// Why an item cannot be removed, or None when it can.
pub fn cannot_remove(path: &Path, layout: &Layout) -> Option<String> {
    if let Some(why) = &layout.look_only {
        return Some(capitalize(why) + ".");
    }
    let target = key(path);
    if let Some(why) = layout.managed_by(&target) {
        return Some(why.into());
    }
    if let Some(why) = risky(path, layout) {
        return Some(why.into());
    }
    if !layout.is_known(&target) && !layout.is_named_root(&target) {
        return Some(t!("refuse.outside").into());
    }
    if layout.through_link(&target) {
        return Some(t!("refuse.link").into());
    }
    None
}

/// Why removing this path could take more than the item itself, or reach
/// into a sealed folder (keys, browser profiles), or None. Checked again
/// right before anything is deleted or moved to the Recycle Bin.
pub fn risky(path: &Path, layout: &Layout) -> Option<&'static str> {
    // First: `Downloads\..\..\Windows` has a key inside Downloads, so no
    // check below could be trusted with it.
    if is_odd_form(path) {
        return Some(t!("refuse.odd_path"));
    }
    let target = key(path);
    // A named root is a cache listed as one item ("CapCut cache"): nothing
    // needs the folder, and removing it as an item empties it.
    if layout.is_protected(&target) && !layout.is_named_root(&target) {
        return Some(t!("refuse.needed"));
    }
    // Same order as the labels, so the label and the refusal say the same thing.
    if is_installer_cache(&target) {
        return Some(installer_cache_refusal());
    }
    if layout.apps().app_at(&target).is_some() {
        return Some(installed_refusal());
    }
    if layout.is_sealed_in(&target) {
        return Some(t!("refuse.sealed"));
    }
    if layout.holds_needed(&target) {
        return Some(t!("refuse.holds_needed"));
    }
    let held = layout.apps().apps_in(path);
    if let Some(first) = held.first() {
        let one = held.iter().all(|app| app.name == first.name);
        return Some(if one { holds_app_refusal() } else { holds_apps_refusal() });
    }
    // A folder around caches listed on their own (a leftover app folder in
    // AppData holding its old `Cache`) goes whole, caches and all: what
    // people come to AppData to clear. The apps on screen take its caches
    // out of Caches too. Any other root inside (a category's own folder)
    // would go with it unseen.
    if layout.holds_root(&target) && !layout.holds_only_named_roots(&target) {
        return Some(t!("refuse.holds_roots"));
    }
    if has_odd_name(path) {
        return Some(t!("refuse.odd_name"));
    }
    // What the person asked to always keep.
    layout.kept().refusal(&target)
}

/// True when a part of the path ends in a dot or a space. Windows drops those
/// when it reads a path, so `backup ` would act on `backup`.
pub fn has_odd_name(path: &Path) -> bool {
    path.components().any(|part| match part {
        std::path::Component::Normal(name) => {
            let name = name.to_string_lossy();
            name.ends_with('.') || name.ends_with(' ')
        }
        _ => false,
    })
}

/// True when the item, or any folder above it, is a junction or link: the
/// path would then lead somewhere other than where the scan found it. Also
/// true when the item or a folder above it may not be looked at: what cannot
/// be checked is not removed. A path that is not there is not a link.
pub fn via_link(path: &Path) -> bool {
    path.ancestors().filter(|p| !p.as_os_str().is_empty()).any(|p| match fs::symlink_metadata(p) {
        Ok(md) => is_link(&md),
        Err(e) => link_check_fails(&e),
    })
}

/// True for an error that leaves open whether a path is a link: any but
/// "not there". Removing the item itself would fail on those anyway.
fn link_check_fails(error: &std::io::Error) -> bool {
    error.kind() != std::io::ErrorKind::NotFound
}

fn capitalize(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map(|c| c.to_uppercase().collect::<String>() + chars.as_str()).unwrap_or_default()
}

/// Caches and the Recycle Bin are deleted for good; everything else goes to the Recycle Bin.
pub fn deletes_for_good(category: CategoryId) -> bool {
    matches!(category, CategoryId::Caches | CategoryId::Trash)
}

/// The category an item is removed as. A cache reached from another list
/// (CapCut's cache, opened from Apps) is still a cache: it is deleted for
/// good, as moving it to the Recycle Bin would free nothing until the bin is
/// emptied. Everything else goes by the list it is shown in.
pub fn removal_category(path: &Path, shown_in: CategoryId, layout: &Layout) -> CategoryId {
    let target = key(path);
    let in_caches = layout.inside_category(CategoryId::Caches, path)
        || (layout.is_named_root(&target) && layout.roots_of(CategoryId::Caches).any(|r| key(&r.path) == target));
    if in_caches { CategoryId::Caches } else { shown_in }
}

/// Moves a file or folder to the Recycle Bin, where it can be restored.
/// Checks once more, right before moving, that it may be removed.
pub fn move_to_recycle_bin(path: &Path, layout: &Layout) -> Result<(), String> {
    let layout = &layout.with_kept_now();
    if let Some(why) = cannot_remove(path, layout) {
        return Err(why);
    }
    if via_link(path) {
        return Err(t!("error.link").into());
    }
    crate::sys::recycle(path)
}

/// Removes as much of a file or folder as it can: things that are in use stay.
/// Returns true when nothing is left.
pub fn remove_all(path: &Path) -> bool {
    let Ok(md) = fs::symlink_metadata(path) else { return true };
    if md.is_dir() && !is_link(&md) {
        if fs::remove_dir_all(path).is_ok() {
            return true;
        }
        // Something inside is in use: take what can be taken.
        if let Ok(entries) = fs::read_dir(path) {
            for entry in entries.flatten() {
                remove_all(&entry.path());
            }
        }
        fs::remove_dir(path).is_ok()
    } else if md.is_dir() {
        fs::remove_dir(path).is_ok()
    } else {
        fs::remove_file(path).is_ok()
    }
}

/// What deleting for good did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Deleted {
    /// All of it went.
    All,
    /// A cache listed as one item ("Chrome cache") was emptied but for the
    /// things in it that were left alone, nearly always files the running
    /// app holds open. `freed` bytes went.
    Partly {
        freed: u64,
        /// Why each thing left was left: [`crate::clean::in_use()`] and the like.
        left: Vec<&'static str>,
    },
}

impl Deleted {
    /// "1 item in use stays", "3 items stay (in use, protected)".
    pub fn left_words(&self) -> Option<String> {
        let Deleted::Partly { left, .. } = self else { return None };
        let count = left.len();
        let mut whys = left.clone();
        whys.sort_unstable();
        whys.dedup();
        Some(match whys.as_slice() {
            [why] => tn!("left.one_why", count, why = why),
            _ => tn!("left.whys", count, whys = whys.join(", ")),
        })
    }
}

/// Deletes for good. Only for things inside the folders of caches or the
/// Recycle Bin; anything else is refused. Checks once more, right before
/// deleting, that nothing else would go with it.
pub fn delete_for_good(path: &Path, category: CategoryId, layout: &Layout) -> Result<Deleted, String> {
    let layout = &layout.with_kept_now();
    let target = key(path);
    if category == CategoryId::Caches && layout.is_named_root(&target) && layout.roots_of(category).any(|r| key(&r.path) == target) {
        return empty_named_root(path, layout);
    }
    if !deletes_for_good(category) || !layout.inside_category(category, path) {
        return Err(t!("error.not_for_good").into());
    }
    if let Some(why) = cannot_remove(path, layout) {
        return Err(why);
    }
    if via_link(path) {
        return Err(t!("error.link").into());
    }
    let gone = remove_all(path);
    if category == CategoryId::Trash {
        drop_record(path, layout);
    }
    if gone { Ok(Deleted::All) } else { Err(t!("error.in_use").into()) }
}

/// Empties a cache listed as one item ("CapCut cache"), keeping the folder
/// itself, the way Clear caches does: everything inside goes through the
/// same checks, and what is in use stays. A running app nearly always holds
/// one file of its cache open, so emptying it is done once anything went;
/// [`Deleted::Partly`] says what stayed.
fn empty_named_root(path: &Path, layout: &Layout) -> Result<Deleted, String> {
    if let Some(why) = cannot_remove(path, layout) {
        return Err(why);
    }
    if via_link(path) {
        return Err(t!("error.link").into());
    }
    let items = crate::clean::plan_folder(path, CategoryId::Caches, &[], layout);
    let result = crate::clean::clean(CategoryId::Caches, &items, layout, false, |_, _| {});
    if result.skipped.is_empty() {
        Ok(Deleted::All)
    } else if result.freed > 0 {
        Ok(Deleted::Partly { freed: result.freed, left: result.skipped.iter().map(|s| s.why).collect() })
    } else {
        Err(t!("error.in_use").into())
    }
}

/// Removes the `$I` record of a Recycle Bin item, but only once its `$R`
/// data is really gone and only for items directly in a Recycle Bin folder.
/// Also forgets the item's original path, as Windows may reuse its name.
pub fn drop_record(path: &Path, layout: &Layout) {
    let gone = matches!(fs::symlink_metadata(path), Err(e) if e.kind() == std::io::ErrorKind::NotFound);
    if !gone {
        return;
    }
    recycle::forget(path);
    let record = layout.roots_of(CategoryId::Trash).find_map(|bin| recycle::record_of(path, &bin.path));
    if let Some(record) = record {
        let _ = fs::remove_file(record);
    }
}

/// Opens Explorer with the item selected. Explorer is started from the
/// Windows folder by its full path, never looked up on the PATH.
pub fn reveal(path: &Path) -> Result<(), String> {
    let mut command = std::process::Command::new(sys::windows_dir().join("explorer.exe"));
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.raw_arg(format!("/select,\"{}\"", path.display()));
    }
    #[cfg(not(windows))]
    command.arg(path);
    command.spawn().map(|_| ()).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn follows_the_biggest_folder_down() {
        let root = std::env::temp_dir().join(format!("spacehound-culprit-{}", std::process::id()));
        let deep = root.join("app").join("node_modules").join("pkg");
        fs::create_dir_all(&deep).unwrap();
        fs::create_dir_all(root.join("small")).unwrap();
        fs::write(deep.join("big.bin"), vec![0u8; 90_000]).unwrap();
        fs::write(root.join("small").join("a.txt"), vec![0u8; 1_000]).unwrap();

        let culprit = find_culprit(&root, &AtomicBool::new(false));
        let names: Vec<String> = culprit.chain.iter().map(|i| crate::paths::name(&i.path)).collect();
        assert_eq!(names, vec!["app", "node_modules"]);
        assert_eq!(culprit.chain[1].size, 90_000);
        assert_eq!(known_size(&root.join("app")), Some(90_000));
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn measures_node_modules_whole_without_remembering_inside_it() {
        let root = temp_folder("culprit-whole");
        let modules = root.join("app").join("node_modules");
        for i in 0..30 {
            fs::create_dir_all(modules.join(format!("pkg{i}")).join("lib")).unwrap();
            fs::write(modules.join(format!("pkg{i}")).join("lib").join("index.js"), vec![0u8; 3_000]).unwrap();
        }
        let culprit = find_culprit(&root, &AtomicBool::new(false));
        let names: Vec<String> = culprit.chain.iter().map(|i| crate::paths::name(&i.path)).collect();
        assert_eq!(names, vec!["app", "node_modules"]);
        assert_eq!(culprit.chain[1].size, 90_000);
        assert_eq!(known_size(&modules), Some(90_000));
        assert_eq!(known_size(&modules.join("pkg0")), None, "nothing inside node_modules is remembered");
        assert_eq!(known_size(&modules.join("pkg0").join("lib")), None);
        forget_sizes(&root);
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn the_size_cache_stays_bounded() {
        let mut map = HashMap::new();
        let walked = |map: &mut HashMap<String, Measured>, i: usize| store(map, format!("c:\\w{i}"), true, |m| m.size = Some(1));
        for i in 0..CACHE_CAP + 500 {
            walked(&mut map, i);
        }
        assert_eq!(map.len(), CACHE_CAP, "a culprit search never grows it past the cap");
        // What the scan dates is kept over what a culprit search only passed.
        store(&mut map, "c:\\scanned".into(), false, |m| m.newest = Some(Some(5)));
        assert_eq!(map["c:\\scanned"].newest, Some(Some(5)));
        assert!(map.len() <= CACHE_CAP);
        for i in 0..CACHE_CAP + 10 {
            store(&mut map, format!("c:\\s{i}"), false, |m| m.newest = Some(None));
        }
        assert_eq!(map.len(), CACHE_CAP, "full of kept folders: nothing more is added");
        // Updating one already there still works, and makes it kept.
        walked(&mut map, CACHE_CAP + 1_000);
        store(&mut map, "c:\\s0".into(), true, |m| m.size = Some(9));
        assert_eq!((map["c:\\s0"].size, map["c:\\s0"].walked), (Some(9), false));
    }

    #[test]
    fn a_culprit_search_remembers_only_big_or_shallow_folders() {
        let leaf =
            |path: &str, size: u64, kids: Vec<Node>| Node { path: PathBuf::from(path), size, newest: None, kids, biggest_file: None };
        let deep = leaf("C:\\a\\b\\c\\small", 10, vec![]);
        let big = leaf("C:\\a\\b\\c\\big", 5_000_000, vec![]);
        let tree = leaf("C:\\a", 5_000_010, vec![leaf("C:\\a\\b", 5_000_010, vec![leaf("C:\\a\\b\\c", 5_000_010, vec![deep, big])])]);
        let mut map = HashMap::new();
        remember(&tree, 0, &mut map);
        let mut keys: Vec<&str> = map.keys().map(String::as_str).collect();
        keys.sort();
        assert_eq!(keys, ["c:\\a", "c:\\a\\b", "c:\\a\\b\\c", "c:\\a\\b\\c\\big"]);
    }

    #[test]
    fn ends_at_one_big_file() {
        let root = std::env::temp_dir().join(format!("spacehound-file-{}", std::process::id()));
        fs::create_dir_all(root.join("videos")).unwrap();
        fs::write(root.join("videos").join("film.mp4"), vec![0u8; 50_000]).unwrap();
        fs::write(root.join("videos").join("note.txt"), vec![0u8; 100]).unwrap();
        let culprit = find_culprit(&root, &AtomicBool::new(false));
        let last = culprit.chain.last().unwrap();
        assert_eq!(crate::paths::name(&last.path), "film.mp4");
        assert!(!last.dir);
        fs::remove_dir_all(&root).unwrap();
    }

    use crate::apps::{InstalledApp, InstalledApps};
    use crate::classify::{Verdict, classify_with, now_ms};
    use crate::layout::Root;
    use crate::test_util::{junction, layout, set_age, temp_folder};

    /// An app folder made 850 days ago whose cache changed 3 days ago, like
    /// CapCut: the folder's own date says 2024, the files inside say now.
    fn capcut(name: &str) -> (PathBuf, PathBuf, i64, i64) {
        let base = temp_folder(name);
        let capcut = base.join("CapCut");
        let cache = capcut.join("User Data").join("Cache");
        fs::create_dir_all(&cache).unwrap();
        fs::create_dir_all(capcut.join("Apps")).unwrap();
        set_age(&capcut.join("Apps").join("CapCut.exe"), 850);
        let fresh = set_age(&cache.join("blob_1"), 3);
        for folder in [&cache, &capcut.join("User Data"), &capcut.join("Apps")] {
            set_age(folder, 850);
        }
        let own = set_age(&capcut, 850);
        (base, capcut, own, fresh)
    }

    fn folder_label(path: &Path, used: &Usage) -> crate::classify::Label {
        let item = Item { path: path.to_path_buf(), size: 1, dir: true };
        classify_with(&item, CategoryId::Apps, Some(used), now_ms(), &InstalledApps::default())
    }

    #[test]
    fn dates_a_folder_by_the_newest_change_inside() {
        let (base, capcut, own, fresh) = capcut("capcut-dates");
        let facts = UsageFacts::default();

        // Not measured yet: only its own date, which never makes it unused.
        let before = usage_with(std::slice::from_ref(&capcut), &facts)[&capcut];
        assert_eq!(before, Usage { at: own, kind: UsageKind::FolderOnly });
        assert_ne!(folder_label(&capcut, &before).verdict, Verdict::Unused);

        // Measured, the way the scan and listings do.
        remember_newest(&capcut, dir_size(&capcut, &AtomicBool::new(false)).newest);
        let after = usage_with(std::slice::from_ref(&capcut), &facts)[&capcut];
        assert_eq!(after, Usage { at: fresh, kind: UsageKind::Changed });
        let label = folder_label(&capcut, &after);
        assert_eq!((label.verdict, label.reason.as_str()), (Verdict::Yours, "changed 3 days ago"));

        forget_sizes(&capcut);
        assert_eq!(usage_with(std::slice::from_ref(&capcut), &facts)[&capcut].kind, UsageKind::FolderOnly);
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn the_scan_and_listings_date_the_folders_they_measure() {
        let (base, capcut, _, fresh) = capcut("capcut-scan");
        let l = layout(&base, vec![Root::new(base.clone(), CategoryId::Documents)], vec![]);
        assert!(!l.remembers_scans(), "test layouts must not touch the real scans.json");
        crate::scan::start_scan(&l).wait();
        let facts = UsageFacts::default();
        assert_eq!(usage_with(std::slice::from_ref(&capcut), &facts)[&capcut], Usage { at: fresh, kind: UsageKind::Changed });

        let user_data = capcut.join("User Data");
        let list = list_folder(&capcut);
        while !list.get().done {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(usage_with(std::slice::from_ref(&user_data), &facts)[&user_data], Usage { at: fresh, kind: UsageKind::Changed });
        forget_sizes(&base);
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn an_app_started_since_counts_as_use() {
        let (base, capcut, _, fresh) = capcut("capcut-launch");
        remember_newest(&capcut, dir_size(&capcut, &AtomicBool::new(false)).newest);
        let exe = key(&capcut.join("Apps").join("CapCut.exe"));
        let ran = |at: i64| UsageFacts { access_times: false, launches: Arc::new(vec![Launch { exe: exe.clone(), at }]) };
        let yesterday = now_ms() - 86_400_000;
        let used = usage_with(std::slice::from_ref(&capcut), &ran(yesterday))[&capcut];
        assert_eq!(used, Usage { at: yesterday, kind: UsageKind::AppOpened });
        assert_eq!(folder_label(&capcut, &used).reason, "app opened 1 day ago");
        // The folder above the program counts too; a run older than the newest change does not.
        let apps = capcut.join("Apps");
        assert_eq!(usage_with(std::slice::from_ref(&apps), &ran(yesterday))[&apps].kind, UsageKind::AppOpened);
        let old = usage_with(std::slice::from_ref(&capcut), &ran(fresh - 86_400_000))[&capcut];
        assert_eq!(old, Usage { at: fresh, kind: UsageKind::Changed });
        // A program elsewhere says nothing about this folder.
        let other =
            UsageFacts { access_times: false, launches: Arc::new(vec![Launch { exe: key(&base.join("CapCutter.exe")), at: yesterday }]) };
        assert_eq!(usage_with(std::slice::from_ref(&capcut), &other)[&capcut].kind, UsageKind::Changed);
        forget_sizes(&base);
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn says_opened_only_when_windows_records_it() {
        let base = temp_folder("access-times");
        let file = base.join("report.pdf");
        fs::write(&file, b"x").unwrap();
        let now = SystemTime::now();
        let times = fs::FileTimes::new().set_modified(now - std::time::Duration::from_secs(400 * 86_400)).set_accessed(now);
        fs::OpenOptions::new().write(true).open(&file).unwrap().set_times(times).unwrap();
        let on = UsageFacts { access_times: true, launches: Arc::default() };
        let off = UsageFacts::default();
        assert_eq!(usage_with(std::slice::from_ref(&file), &on)[&file].kind, UsageKind::Opened);
        let used = usage_with(std::slice::from_ref(&file), &off)[&file];
        assert_eq!(used.kind, UsageKind::Changed);
        assert!(now_ms() - used.at > 399 * 86_400_000);
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn refuses_installed_app_folders_but_not_what_is_inside() {
        let base = Path::new("C:\\sh-test");
        let local = base.join("local");
        let uninstall = "\"C:\\sh-test\\local\\CapCut\\Apps\\uninst.exe\"";
        let apps = InstalledApps::new(vec![
            InstalledApp { name: "CapCut".into(), folder: local.join("CapCut\\Apps"), uninstall: Some(uninstall.into()) },
            InstalledApp { name: "Discord".into(), folder: local.join("Discord"), uninstall: None },
        ]);
        let l = layout(base, vec![Root::new(local.clone(), CategoryId::Apps)], vec![]).with_apps(Arc::new(apps));
        let refused = |path: PathBuf| assert_eq!(cannot_remove(&path, &l).as_deref(), Some(installed_refusal()), "{}", path.display());
        refused(local.join("CapCut"));
        refused(local.join("CapCut\\Apps"));
        refused(local.join("discord"));
        assert!(move_to_recycle_bin(&local.join("CapCut"), &l).is_err());
        assert_eq!(risky(&local.join("Discord"), &l), Some(installed_refusal()));
        // Its cache, and anything inside the app's own folder, stay removable.
        assert!(cannot_remove(&local.join("CapCut\\User Data\\Cache"), &l).is_none());
        assert!(cannot_remove(&local.join("CapCut\\User Data"), &l).is_none());
        assert!(cannot_remove(&local.join("Discord\\Cache"), &l).is_none());
        assert!(cannot_remove(&local.join("Discord app"), &l).is_none());
        // What an Uninstall button would run.
        let found = l.apps_in(&local.join("CapCut"));
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].uninstall.as_deref(), Some(uninstall));
        assert!(l.apps_in(&local.join("CapCut\\User Data")).is_empty());
    }

    #[test]
    fn folders_holding_apps_are_refused_as_holders_not_as_an_app() {
        let base = Path::new("C:\\sh-test");
        let tools = base.join("Tools");
        let cache = base.join("ProgramData\\Package Cache");
        let apps = InstalledApps::new(vec![
            InstalledApp { name: "Editor".into(), folder: tools.join("Editor"), uninstall: None },
            InstalledApp { name: "Pixel Studio".into(), folder: tools.join("Viewer\\bin"), uninstall: None },
            InstalledApp { name: "Visual C++ x64".into(), folder: cache.join("{1}"), uninstall: None },
            InstalledApp { name: "Visual C++ x86".into(), folder: cache.join("{2}"), uninstall: None },
        ]);
        let l = layout(base, vec![Root::new(base.to_path_buf(), CategoryId::Documents)], vec![]).with_apps(Arc::new(apps.clone()));
        let refusal = |path: PathBuf| cannot_remove(&path, &l);
        assert_eq!(refusal(tools.clone()).as_deref(), Some(holds_apps_refusal()));
        assert_eq!(refusal(tools.join("Viewer")).as_deref(), Some(holds_app_refusal()), "holds Viewer\\bin, is not named after it");
        assert_eq!(refusal(tools.join("Editor")).as_deref(), Some(installed_refusal()));
        for path in [cache.clone(), cache.join("{1}"), cache.join("{1}\\vc_redist.x64.exe")] {
            assert_eq!(refusal(path.clone()).as_deref(), Some(installer_cache_refusal()), "{}", path.display());
        }
        // The label agrees: an app only where the refusal says it is one.
        let label = |path: &Path| {
            let item = Item { path: path.to_path_buf(), size: 1, dir: true };
            classify_with(&item, CategoryId::Documents, None, now_ms(), &apps).reason
        };
        assert_eq!(label(&tools.join("Editor")), crate::apps::installed_reason());
        assert_ne!(label(&tools), crate::apps::installed_reason());
        assert_ne!(label(&tools.join("Viewer")), crate::apps::installed_reason());
        assert_eq!(label(&cache), crate::apps::installer_cache_reason());
        assert_eq!(label(&cache.join("{2}")), crate::apps::installer_cache_reason());
    }

    #[test]
    fn refuses_folders_holding_protected_ones() {
        let base = Path::new("C:\\sh-test");
        let local = base.join("local");
        let l = layout(
            base,
            vec![
                Root::new(local.clone(), CategoryId::Apps),
                Root::new(local.join("Google\\Chrome\\User Data\\Default\\Cache"), CategoryId::Caches),
            ],
            vec![local.join("Google\\Chrome\\User Data")],
        );
        // Removing Google as one item would take Chrome's profile with it.
        assert!(cannot_remove(&local.join("Google"), &l).is_some());
        assert!(cannot_remove(&local.join("Google\\Chrome"), &l).is_some());
        assert!(cannot_remove(&local.join("Google\\Chrome\\User Data"), &l).is_some());
        // A folder holding a scan root is refused too.
        assert!(cannot_remove(&local.join("Google\\Chrome\\User Data\\Default"), &l).is_some());
        assert!(cannot_remove(&local.join("Slack"), &l).is_none());
        assert!(cannot_remove(&local.join("Google\\Chrome\\User Data\\Default\\Cache\\f_0001"), &l).is_none());
    }

    #[test]
    fn refuses_what_sealed_folders_keep() {
        let base = Path::new("C:\\sh-test");
        let home = base.join("home");
        let local = home.join("AppData\\Local");
        let chrome = local.join("Google\\Chrome\\User Data");
        let l = layout(
            base,
            vec![
                Root { path: home.clone(), category: CategoryId::Documents, hidden: Some(CategoryId::Developer), name: None },
                Root::new(local.clone(), CategoryId::Apps),
                Root::new(chrome.join("Default\\Cache"), CategoryId::Caches),
                Root::new(local.join("Microsoft\\Windows\\INetCache"), CategoryId::Caches),
            ],
            vec![home.join("AppData")],
        )
        .seal(vec![home.join(".ssh"), home.join(".gnupg"), chrome.clone(), local.join("Microsoft")]);
        let refused = |path: PathBuf| {
            let why = cannot_remove(&path, &l).unwrap_or_else(|| panic!("{} should be refused", path.display()));
            assert_eq!(why, t!("refuse.sealed"), "{}", path.display());
        };
        refused(home.join(".ssh\\id_ed25519"));
        refused(home.join(".gnupg\\private-keys-v1.d\\ABC.key"));
        refused(chrome.join("Default\\Login Data"));
        refused(chrome.join("Default\\Network"));
        refused(local.join("Microsoft\\Credentials\\DFBE70A7"));
        refused(local.join("Microsoft\\Windows"));
        // Case and separators do not matter.
        refused(PathBuf::from("c:/SH-TEST/Home/.SSH/id_rsa"));
        assert!(move_to_recycle_bin(&home.join(".ssh\\id_ed25519"), &l).is_err());

        // The sealed folders themselves stay protected.
        assert!(cannot_remove(&home.join(".ssh"), &l).is_some());
        // Cache roots inside a sealed folder stay clearable.
        assert!(cannot_remove(&chrome.join("Default\\Cache\\f_0001"), &l).is_none());
        assert!(cannot_remove(&chrome.join("Default\\Cache\\Cache_Data\\data_1"), &l).is_none());
        assert!(cannot_remove(&local.join("Microsoft\\Windows\\INetCache\\IE\\x.dat"), &l).is_none());
        // Look-alikes and leftovers are not sealed.
        assert!(cannot_remove(&home.join(".ssh-backup\\id_rsa"), &l).is_none());
        assert!(cannot_remove(&home.join(".ssh-backup"), &l).is_none());
        assert!(cannot_remove(&local.join("OldApp"), &l).is_none());
        assert!(cannot_remove(&home.join("AppData\\Roaming\\OldApp\\settings.json"), &l).is_none());
    }

    #[test]
    fn refuses_names_ending_in_a_dot_or_space() {
        let base = Path::new("C:\\sh-test");
        let l = layout(base, vec![Root::new(base.join("docs"), CategoryId::Documents)], vec![]);
        assert!(has_odd_name(Path::new("C:\\docs\\backup ")));
        assert!(has_odd_name(Path::new("C:\\docs\\backup.")));
        assert!(has_odd_name(Path::new("C:\\docs\\old.\\a.txt")));
        assert!(!has_odd_name(Path::new("C:\\docs\\.git")));
        assert!(!has_odd_name(Path::new("C:\\docs\\a b.txt")));
        assert!(cannot_remove(&base.join("docs\\backup "), &l).is_some());
        assert!(cannot_remove(&base.join("docs\\backup."), &l).is_some());
        assert!(cannot_remove(&base.join("docs\\backup"), &l).is_none());
        assert!(move_to_recycle_bin(&base.join("docs\\backup "), &l).is_err());
    }

    #[test]
    fn says_why_a_folder_holding_a_root_stays() {
        let base = Path::new("C:\\sh-test");
        let cargo = base.join(".cargo");
        let l = layout(
            base,
            vec![Root::new(cargo.clone(), CategoryId::Developer), Root::new(cargo.join("registry\\cache"), CategoryId::Caches)],
            vec![],
        );
        let why = cannot_remove(&cargo.join("registry"), &l).unwrap();
        assert!(why.contains("measures on their own"), "{why}");
    }

    #[test]
    fn a_leftover_app_folder_around_its_caches_stays_removable() {
        let base = Path::new("C:\\sh-test");
        let local = base.join("local");
        let roots = vec![
            Root::new(local.clone(), CategoryId::Apps),
            Root::named(local.join("Televzr\\Cache"), CategoryId::Caches, "Televzr cache"),
            Root::named(local.join("Televzr\\logs"), CategoryId::Caches, "Televzr logs"),
            Root::named(local.join("Chatty\\Cache"), CategoryId::Caches, "Chatty cache"),
            // A category's own folder inside: that one stays refused.
            Root::new(local.join("Mixed\\Projects"), CategoryId::Documents),
            Root::named(local.join("Mixed\\Cache"), CategoryId::Caches, "Mixed cache"),
        ];
        let apps = InstalledApps::new(vec![InstalledApp { name: "Chatty".into(), folder: local.join("Chatty"), uninstall: None }]);
        let l = layout(base, roots, vec![]).with_apps(Arc::new(apps));
        // No app is installed there any more: the folder goes whole, caches and all.
        assert_eq!(cannot_remove(&local.join("Televzr"), &l), None);
        assert_eq!(risky(&local.join("Televzr"), &l), None);
        // Installed, it is the app's, whatever caches it holds.
        assert_eq!(cannot_remove(&local.join("Chatty"), &l).as_deref(), Some(installed_refusal()));
        let why = cannot_remove(&local.join("Mixed"), &l).unwrap();
        assert!(why.contains("measures on their own"), "{why}");
    }

    #[cfg(windows)]
    #[test]
    fn emptying_a_named_cache_with_a_file_in_use_takes_the_rest() {
        use std::os::windows::fs::OpenOptionsExt;
        let base = temp_folder("named-in-use");
        let cache = base.join("App\\Cache");
        fs::create_dir_all(cache.join("Cache_Data")).unwrap();
        fs::write(cache.join("Cache_Data\\data_1"), vec![0u8; 9_000]).unwrap();
        fs::write(cache.join("index"), vec![0u8; 100]).unwrap();
        let l = layout(
            &base,
            vec![Root::new(base.clone(), CategoryId::Apps), Root::named(cache.clone(), CategoryId::Caches, "App cache")],
            vec![],
        );
        // The running app holds its index open.
        let held = fs::OpenOptions::new().read(true).share_mode(0).open(cache.join("index")).unwrap();
        let done = delete_for_good(&cache, CategoryId::Caches, &l).unwrap();
        assert_eq!(done, Deleted::Partly { freed: 9_000, left: vec![crate::clean::in_use()] });
        assert_eq!(done.left_words().as_deref(), Some("1 item in use stays"));
        assert!(!cache.join("Cache_Data").exists() && cache.join("index").exists());
        // All of it in use: nothing went, which is a failure.
        assert!(delete_for_good(&cache, CategoryId::Caches, &l).is_err());
        drop(held);
        assert_eq!(delete_for_good(&cache, CategoryId::Caches, &l), Ok(Deleted::All));
        assert!(cache.is_dir());
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn says_what_a_partly_emptied_cache_left() {
        let partly = |left: Vec<&'static str>| Deleted::Partly { freed: 1, left }.left_words().unwrap();
        assert_eq!(partly(vec!["in use", "in use", "in use"]), "3 items in use stay");
        assert_eq!(partly(vec!["in use", "protected"]), "2 items stay (in use, protected)");
        assert_eq!(Deleted::All.left_words(), None);
    }

    #[test]
    fn deletes_for_good_only_inside_caches_and_the_bin() {
        let base = temp_folder("for-good");
        let docs = base.join("docs");
        let cache = base.join("cache");
        fs::create_dir_all(&docs).unwrap();
        fs::create_dir_all(&cache).unwrap();
        fs::write(docs.join("photo.jpg"), b"keep").unwrap();
        let l = layout(&base, vec![Root::new(docs.clone(), CategoryId::Documents), Root::new(cache.clone(), CategoryId::Caches)], vec![]);
        assert!(delete_for_good(&docs.join("photo.jpg"), CategoryId::Caches, &l).is_err());
        assert!(delete_for_good(&docs.join("photo.jpg"), CategoryId::Documents, &l).is_err());
        assert!(docs.join("photo.jpg").exists());
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn refuses_up_front_below_a_linked_folder() {
        let base = temp_folder("linked-root");
        let real = base.join("real");
        fs::create_dir_all(real.join("cache")).unwrap();
        fs::write(real.join("cache").join("old.tmp"), b"junk").unwrap();
        let link = base.join("link");
        if !junction(&link, &real) {
            eprintln!("skipped: could not make a junction");
            fs::remove_dir_all(&base).unwrap();
            return;
        }
        let l = layout(&base, vec![Root::new(link.join("cache"), CategoryId::Caches)], vec![]);
        let why = cannot_remove(&link.join("cache").join("old.tmp"), &l).unwrap();
        assert!(why.contains("junction"), "{why}");
        assert!(real.join("cache").join("old.tmp").exists());
        fs::remove_dir(&link).unwrap();
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn deletes_i_records_only_beside_gone_r_items() {
        let base = temp_folder("pairs");
        let bin = base.join("bin");
        fs::create_dir_all(bin.join("$RAB")).unwrap();
        fs::write(bin.join("$IAB"), b"record").unwrap();
        // A deleted folder that held files named like bin entries.
        fs::write(bin.join("$RAB").join("$RXY"), b"data").unwrap();
        fs::write(bin.join("$RAB").join("$IXY"), b"your file").unwrap();
        let l = layout(&base, vec![Root::new(bin.clone(), CategoryId::Trash)], vec![]);

        delete_for_good(&bin.join("$RAB").join("$RXY"), CategoryId::Trash, &l).unwrap();
        assert!(bin.join("$RAB").join("$IXY").exists(), "not a record: its parent is not the bin");

        delete_for_good(&bin.join("$RAB"), CategoryId::Trash, &l).unwrap();
        assert!(!bin.join("$RAB").exists());
        assert!(!bin.join("$IAB").exists());
        fs::remove_dir_all(&base).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn keeps_the_record_while_the_item_is_in_use() {
        use std::os::windows::fs::OpenOptionsExt;
        let base = temp_folder("in-use");
        let bin = base.join("bin");
        fs::create_dir_all(&bin).unwrap();
        fs::write(bin.join("$RCD.txt"), b"data").unwrap();
        fs::write(bin.join("$ICD.txt"), b"record").unwrap();
        let l = layout(&base, vec![Root::new(bin.clone(), CategoryId::Trash)], vec![]);
        // Opened without sharing: nobody may delete it while this is held.
        let held = fs::OpenOptions::new().read(true).share_mode(0).open(bin.join("$RCD.txt")).unwrap();
        assert!(delete_for_good(&bin.join("$RCD.txt"), CategoryId::Trash, &l).is_err());
        assert!(bin.join("$ICD.txt").exists());
        drop(held);
        delete_for_good(&bin.join("$RCD.txt"), CategoryId::Trash, &l).unwrap();
        assert!(!bin.join("$ICD.txt").exists());
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn refuses_paths_that_climb_out_with_dot_dot() {
        let base = Path::new("C:\\sh-test");
        let home = base.join("home");
        let downloads = home.join("Downloads");
        let l = layout(
            base,
            vec![Root::new(downloads.clone(), CategoryId::Documents), Root::new(base.join("cache"), CategoryId::Caches)],
            vec![],
        );
        let sneaky = downloads.join("..\\..\\Windows");
        // The key alone says it is inside Downloads.
        assert!(l.is_known(&key(&sneaky)));
        assert_eq!(risky(&sneaky, &l), Some(t!("refuse.odd_path")));
        assert_eq!(cannot_remove(&sneaky, &l).as_deref(), Some(t!("refuse.odd_path")));
        assert!(move_to_recycle_bin(&sneaky, &l).is_err());
        let up_in_cache = base.join("cache\\..\\home\\Downloads\\photo.jpg");
        assert!(delete_for_good(&up_in_cache, CategoryId::Caches, &l).is_err());
        assert!(cannot_remove(&downloads.join("ok\\..\\x"), &l).is_some());
        for odd in [r"\\.\C:\sh-test\home\Downloads\a", r"\\?\GLOBALROOT\Device\HarddiskVolume3\sh-test\home\Downloads\a"] {
            assert!(cannot_remove(Path::new(odd), &l).is_some(), "{odd}");
        }
        // The plain item, and its `\\?\` spelling, are still removable.
        assert_eq!(cannot_remove(&downloads.join("setup.exe"), &l), None);
        assert_eq!(cannot_remove(Path::new(r"\\?\C:\sh-test\home\Downloads\setup.exe"), &l), None);
    }

    #[test]
    fn a_link_check_that_cannot_be_made_refuses() {
        use std::io::{Error, ErrorKind};
        assert!(link_check_fails(&Error::from(ErrorKind::PermissionDenied)));
        assert!(link_check_fails(&Error::other("device not ready")));
        assert!(!link_check_fails(&Error::from(ErrorKind::NotFound)));
        // Nothing there: nothing to follow.
        let base = temp_folder("via-link-missing");
        assert!(!via_link(&base.join("gone").join("deeper")));
        assert!(!via_link(&base));
        fs::remove_dir_all(&base).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn a_folder_that_may_not_be_read_refuses_what_is_below_it() {
        // A folder this account may not list, whose contents inherit a deny on
        // reading attributes: Windows answers access denied for anything below it.
        let base = temp_folder("via-link-denied");
        let locked = base.join("locked");
        fs::create_dir_all(locked.join("inner")).unwrap();
        let me = std::env::var("USERNAME").unwrap_or_default();
        let deny = std::process::Command::new(crate::sys::system_program("icacls.exe"))
            .arg(&locked)
            .args(["/deny", &format!("{me}:(OI)(CI)(RA,RD)")])
            .output()
            .is_ok_and(|o| o.status.success());
        let denied =
            deny && matches!(fs::symlink_metadata(locked.join("inner")), Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied);
        if denied {
            assert!(via_link(&locked.join("inner")), "an unreadable folder above it refuses");
        } else {
            eprintln!("skipped: could not deny access to a test folder");
        }
        let _ = std::process::Command::new(crate::sys::system_program("icacls.exe")).arg(&locked).arg("/reset").arg("/T").output();
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn will_not_delete_through_a_junction() {
        let base = temp_folder("via-link");
        let outside = base.join("outside");
        let cache = base.join("cache");
        fs::create_dir_all(&outside).unwrap();
        fs::create_dir_all(&cache).unwrap();
        fs::write(outside.join("keep.txt"), b"keep").unwrap();
        if !junction(&cache.join("link"), &outside) {
            eprintln!("skipped: could not make a junction");
            fs::remove_dir_all(&base).unwrap();
            return;
        }
        let l = layout(&base, vec![Root::new(cache.clone(), CategoryId::Caches)], vec![]);
        assert!(via_link(&cache.join("link")));
        assert!(via_link(&cache.join("link").join("keep.txt")));
        assert!(!via_link(&cache));
        assert!(delete_for_good(&cache.join("link").join("keep.txt"), CategoryId::Caches, &l).is_err());
        assert!(outside.join("keep.txt").exists());
        fs::remove_dir(cache.join("link")).unwrap();
        fs::remove_dir_all(&base).unwrap();
    }
}
