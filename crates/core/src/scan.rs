//! Measures a drive: every root is opened, every folder in it measured in
//! parallel, and the result is added up per category while the screen watches.

use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime};

use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::categories::{CategoryId, PerCategory};
use crate::developer::{self, DevFolder};
use crate::drives::{Space, disk_space};
use crate::growth;
use crate::history::{self, Estimate, PastScan};
use crate::layout::Layout;
use crate::paths::{at_or_inside, inside, key, name};
use crate::saved::{self, SavedScan};
use crate::sys::list_dir;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Item {
    pub path: PathBuf,
    pub size: u64,
    /// True for folders, which can be opened for a closer look.
    pub dir: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Phase {
    Scanning,
    Done,
}

#[derive(Clone, Debug)]
pub struct ScanSnapshot {
    pub phase: Phase,
    pub space: Space,
    /// Sum of what was measured, before unmeasured space is added to System data.
    pub measured: u64,
    pub sizes: PerCategory<u64>,
    /// Measured items per category, largest first.
    pub items: PerCategory<Vec<Item>>,
    /// Path being measured right now.
    pub current: String,
    /// Folders this account may not read.
    pub blocked: Vec<PathBuf>,
    /// The last full scan of this drive, when one finished before: how long
    /// this one will probably take. See [`ScanSnapshot::estimate`].
    pub past: Option<PastScan>,
    /// Project folders that rebuild (node_modules, target, .venv), found
    /// while measuring your files. See [`developer::quick_wins`].
    pub developer: Vec<DevFolder>,
    /// The largest files of the whole drive, largest first, wherever they
    /// are. Known once the scan is done.
    pub largest: Vec<LargeFile>,
    /// An earlier scan of the drive to compare this one with, once it is
    /// done. See [`growth`].
    pub before: Option<Arc<SavedScan>>,
}

/// One of the largest files of the drive.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LargeFile {
    pub path: PathBuf,
    pub size: u64,
    /// The category the scan counted it in. What may be done with it, and
    /// what is said about it, goes by this as in that category's own list.
    pub category: CategoryId,
}

impl LargeFile {
    pub fn item(&self) -> Item {
        Item { path: self.path.clone(), size: self.size, dir: false }
    }
}

/// Largest files kept: as many as the apps list.
pub const LARGEST: usize = 150;
/// Files smaller than this are not worth a place among the largest.
const LARGE: u64 = 1_000_000;

/// Collects the largest files while the drive is measured, on every thread at
/// once. Holds a few hundred at most, however many files there are.
struct Largest {
    /// Files of this size or less can no longer make the list: nearly every
    /// file is turned away here, without a lock.
    floor: AtomicU64,
    files: Mutex<Vec<LargeFile>>,
}

impl Default for Largest {
    fn default() -> Largest {
        Largest { floor: AtomicU64::new(LARGE - 1), files: Mutex::default() }
    }
}

impl Largest {
    fn offer(&self, size: u64, category: CategoryId, path: impl FnOnce() -> PathBuf) {
        if size <= self.floor.load(Ordering::Relaxed) {
            return;
        }
        let file = LargeFile { path: path(), size, category };
        let Ok(mut files) = self.files.lock() else { return };
        files.push(file);
        if files.len() >= 2 * LARGEST {
            keep_largest(&mut files);
            // Not quite the smallest kept: one of the same size may still take its place by name.
            self.floor.store(files.last().map_or(0, |f| f.size - 1), Ordering::Relaxed);
        }
    }

    fn take(&self) -> Vec<LargeFile> {
        let mut files = self.files.lock().map(|mut files| std::mem::take(&mut *files)).unwrap_or_default();
        keep_largest(&mut files);
        files
    }
}

/// Largest first, then by path so two scans of the same drive agree.
fn keep_largest(files: &mut Vec<LargeFile>) {
    files.sort_by(|a, b| b.size.cmp(&a.size).then_with(|| a.path.cmp(&b.path)));
    files.truncate(LARGEST);
}

/// Finished scans of the drives looked at, by drive id, so going back to a
/// drive is instant. Only the few looked at last are kept: each holds every
/// item it measured, and a PC with many drives would otherwise keep them all.
#[derive(Clone, Debug, Default)]
pub struct RecentScans {
    /// Oldest first.
    scans: Vec<(String, ScanSnapshot)>,
}

impl RecentScans {
    /// How many drives' scans are kept at most.
    pub const CAP: usize = 3;

    pub fn get(&self, drive: &str) -> Option<&ScanSnapshot> {
        self.scans.iter().find(|(id, _)| id == drive).map(|(_, scan)| scan)
    }

    pub fn contains_key(&self, drive: &str) -> bool {
        self.get(drive).is_some()
    }

    /// Keeps a drive's scan as the newest. Returns the drive whose scan was
    /// dropped to make room, if any.
    pub fn insert(&mut self, drive: String, scan: ScanSnapshot) -> Option<String> {
        self.scans.retain(|(id, _)| *id != drive);
        self.scans.push((drive, scan));
        (self.scans.len() > Self::CAP).then(|| self.scans.remove(0).0)
    }

    pub fn clear(&mut self) {
        self.scans.clear();
    }
}

impl Default for ScanSnapshot {
    fn default() -> Self {
        ScanSnapshot {
            phase: Phase::Scanning,
            space: Space::default(),
            measured: 0,
            sizes: [0; 9],
            items: std::array::from_fn(|_| Vec::new()),
            current: String::new(),
            blocked: Vec::new(),
            past: None,
            developer: Vec::new(),
            largest: Vec::new(),
            before: None,
        }
    }
}

impl ScanSnapshot {
    pub fn size(&self, category: CategoryId) -> u64 {
        self.sizes[category.index()]
    }

    pub fn items(&self, category: CategoryId) -> &[Item] {
        &self.items[category.index()]
    }

    /// What clearing the whole category would take: its size without what the
    /// person asked to always keep.
    pub fn clearable(&self, category: CategoryId, layout: &Layout) -> u64 {
        let kept = layout.kept();
        if kept.unreadable() {
            return 0;
        }
        if kept.paths().is_empty() {
            return self.size(category);
        }
        let stays: u64 = self.items(category).iter().filter(|i| kept.touches(&i.path)).map(|i| i.size).sum();
        self.size(category).saturating_sub(stays)
    }

    /// Takes out of the largest files those at or inside a path that is gone.
    pub fn forget_largest(&mut self, path: &Path) {
        let gone = key(path);
        self.largest.retain(|f| !at_or_inside(&key(&f.path), &gone));
    }

    /// What the drive reports as used beyond what the scan measured.
    pub fn unmeasured(&self) -> u64 {
        self.space.used.saturating_sub(self.measured)
    }

    /// How far along this scan is after `elapsed`, judged by how long the
    /// last scan of the drive took. None when there was no last scan.
    pub fn estimate(&self, elapsed: Duration) -> Option<Estimate> {
        self.past.as_ref().map(|past| history::estimate(past, self.measured, elapsed))
    }

    fn add(&mut self, category: CategoryId, bytes: u64) {
        self.sizes[category.index()] += bytes;
        self.measured += bytes;
    }

    /// Adds a measured folder to its category, and to its list when it holds
    /// anything. A folder this account may not read is noted, unless it is
    /// System data's or something inside it could be read.
    fn count(&mut self, path: &Path, category: CategoryId, measure: &Measure) {
        self.add(category, measure.bytes);
        if measure.bytes > 0 {
            self.items[category.index()].push(Item { path: path.to_path_buf(), size: measure.bytes, dir: true });
        }
        if measure.denied && measure.bytes < 1_000_000 && category != CategoryId::System {
            self.blocked.push(path.to_path_buf());
        }
    }

    pub fn sort(&mut self) {
        for list in &mut self.items {
            list.sort_by_key(|item| std::cmp::Reverse(item.size));
        }
    }
}

/// Bytes in a folder and everything inside it, the newest change in there,
/// and whether the folder itself could not be read. Links and junctions are
/// not followed.
pub struct Measure {
    pub bytes: u64,
    pub denied: bool,
    /// The latest modified time of anything inside, in milliseconds since
    /// 1970: what "last changed" means for a folder. A folder's own time only
    /// moves when something is added to it or taken out, so an app folder
    /// made in 2024 whose files changed today would otherwise look untouched.
    /// None when nothing inside has a time (an empty folder).
    pub newest: Option<i64>,
}

/// When a file or folder was last modified, in milliseconds since 1970.
pub fn modified_ms(md: &fs::Metadata) -> Option<i64> {
    let since = md.modified().ok()?.duration_since(SystemTime::UNIX_EPOCH).ok()?;
    i64::try_from(since.as_millis()).ok()
}

pub fn dir_size(path: &Path, cancel: &AtomicBool) -> Measure {
    measure_dir(path, cancel, Notes::default())
}

/// Developer folders noted while measuring.
type Noted = Mutex<Vec<DevFolder>>;

/// What to write down on the way while measuring a folder; nothing by default.
#[derive(Clone, Copy, Default)]
struct Notes<'a> {
    developer: Option<&'a Noted>,
    /// The largest files, and the category the files of this folder count in.
    largest: Option<(&'a Largest, CategoryId)>,
}

impl<'a> Notes<'a> {
    /// For a folder that counts in one category, developer folders left out.
    fn files(largest: &'a Largest, category: CategoryId) -> Notes<'a> {
        Notes { developer: None, largest: Some((largest, category)) }
    }
}

/// [`dir_size`], taking `notes` on the way. Nothing inside a noted developer
/// folder is noted again: a node_modules holds hundreds more.
fn measure_dir(path: &Path, cancel: &AtomicBool, notes: Notes) -> Measure {
    if cancel.load(Ordering::Relaxed) {
        return Measure { bytes: 0, denied: false, newest: None };
    }
    let mut bytes = 0;
    let mut newest = None;
    let mut folders = Vec::new();
    let listed = list_dir(path, |entry| {
        if entry.is_link() {
            return;
        }
        newest = newest.max(entry.modified_ms());
        if entry.is_dir() {
            folders.push(entry.path_in(path));
        } else {
            let size = entry.bytes();
            bytes += size;
            if let Some((largest, category)) = notes.largest {
                largest.offer(size, category, || entry.path_in(path));
            }
        }
    });
    if let Err(error) = listed {
        return Measure { bytes: 0, denied: error.kind() == ErrorKind::PermissionDenied, newest: None };
    }
    let (inner, inner_newest) = folders
        .par_iter()
        .map(|folder| {
            let measure = measure_noting(folder, cancel, notes);
            (measure.bytes, measure.newest)
        })
        .reduce(|| (0, None), |a, b| (a.0 + b.0, a.1.max(b.1)));
    Measure { bytes: bytes + inner, denied: false, newest: newest.max(inner_newest) }
}

/// Measures a folder, noting it when it is a developer folder and the ones
/// inside it otherwise.
fn measure_noting(folder: &Path, cancel: &AtomicBool, notes: Notes) -> Measure {
    let Some(noted) = notes.developer else { return measure_dir(folder, cancel, notes) };
    let Some(kind) = developer::kind_of(folder) else { return measure_dir(folder, cancel, notes) };
    let measure = measure_dir(folder, cancel, Notes { developer: None, ..notes });
    if let Ok(mut list) = noted.lock() {
        list.push(DevFolder { path: folder.to_path_buf(), size: measure.bytes, newest: measure.newest, kind });
    }
    measure
}

/// A named root measured on the way through the folder around it.
struct Inner {
    path: PathBuf,
    category: CategoryId,
    measure: Measure,
}

/// A folder around named roots, measured without them, and the roots in
/// `held` it reached on the way, each measured whole.
struct Around {
    measure: Measure,
    inner: Vec<Inner>,
}

/// Measures a folder that holds named roots (an app folder around its
/// caches), leaving their bytes out: they are listed on their own. The
/// roots in `held` are measured here too, so the newest change inside them
/// counts toward the folder's: a cache that changed today means the app
/// was used today, though the cache folder's own date (Chromium writes into
/// `Cache\Cache_Data`) may be years old.
fn measure_without_roots(path: &Path, layout: &Layout, held: &[(PathBuf, CategoryId)], cancel: &AtomicBool, notes: Notes) -> Around {
    let mut bytes = 0;
    let mut newest = None;
    let mut folders = Vec::new();
    let mut holders = Vec::new();
    let mut roots = Vec::new();
    let listed = list_dir(path, |entry| {
        if entry.is_link() {
            return;
        }
        newest = newest.max(entry.modified_ms());
        if !entry.is_dir() {
            let size = entry.bytes();
            bytes += size;
            if let Some((largest, category)) = notes.largest {
                largest.offer(size, category, || entry.path_in(path));
            }
            return;
        }
        let child = entry.path_in(path);
        let child_key = key(&child);
        if layout.is_root(&child_key) {
            if let Some((path, category)) = held.iter().find(|(p, _)| key(p) == child_key) {
                roots.push((path.clone(), *category));
            }
            return;
        }
        if layout.holds_root(&child_key) { holders.push(child) } else { folders.push(child) }
    });
    if let Err(error) = listed {
        let measure = Measure { bytes: 0, denied: error.kind() == ErrorKind::PermissionDenied, newest: None };
        return Around { measure, inner: Vec::new() };
    }
    let parts: Vec<Measure> = folders.par_iter().map(|f| measure_noting(f, cancel, notes)).collect();
    let mut inner: Vec<Inner> = roots
        .into_par_iter()
        .map(|(path, category)| {
            // Files in a cache inside the app count as caches, not as the app's.
            let notes = notes.largest.map(|(largest, _)| Notes::files(largest, category)).unwrap_or_default();
            Inner { measure: measure_dir(&path, cancel, notes), path, category }
        })
        .collect();
    for part in parts {
        bytes += part.bytes;
        newest = newest.max(part.newest);
    }
    for root in &inner {
        newest = newest.max(root.measure.newest);
    }
    for holder in &holders {
        let around = measure_without_roots(holder, layout, held, cancel, notes);
        bytes += around.measure.bytes;
        newest = newest.max(around.measure.newest);
        inner.extend(around.inner);
    }
    Around { measure: Measure { bytes, denied: false, newest }, inner }
}

/// A scan running on its own threads. The screen reads it whenever `version` moves.
#[derive(Clone)]
pub struct ScanHandle {
    shared: Arc<Mutex<ScanSnapshot>>,
    version: Arc<AtomicU64>,
    cancel: Arc<AtomicBool>,
}

impl ScanHandle {
    pub fn new() -> ScanHandle {
        ScanHandle {
            shared: Arc::new(Mutex::new(ScanSnapshot::default())),
            version: Arc::new(AtomicU64::new(1)),
            cancel: Arc::new(AtomicBool::new(false)),
        }
    }

    /// Bumped every time the snapshot changes.
    pub fn version(&self) -> u64 {
        self.version.load(Ordering::Acquire)
    }

    /// A copy of the scan so far, items sorted largest first.
    pub fn snapshot(&self) -> ScanSnapshot {
        let mut snap = self.shared.lock().map(|s| s.clone()).unwrap_or_default();
        snap.sort();
        snap
    }

    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }

    pub fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    pub fn update(&self, change: impl FnOnce(&mut ScanSnapshot)) {
        if let Ok(mut snap) = self.shared.lock() {
            change(&mut snap);
        }
        self.version.fetch_add(1, Ordering::Release);
    }

    pub fn is_done(&self) -> bool {
        self.shared.lock().map(|s| s.phase == Phase::Done).unwrap_or(true)
    }

    /// Waits for the scan to finish and returns it.
    pub fn wait(&self) -> ScanSnapshot {
        while !self.is_done() && !self.cancelled() {
            std::thread::sleep(std::time::Duration::from_millis(30));
        }
        self.snapshot()
    }
}

impl Default for ScanHandle {
    fn default() -> Self {
        Self::new()
    }
}

struct Unit {
    path: PathBuf,
    category: CategoryId,
    /// True for a folder around named roots: measured without them.
    around_roots: bool,
    /// For a folder around named roots, those roots: measured and listed
    /// along with it, rather than as units of their own.
    held: Vec<(PathBuf, CategoryId)>,
}

impl Unit {
    fn new(path: PathBuf, category: CategoryId, around_roots: bool) -> Unit {
        Unit { path, category, around_roots, held: Vec::new() }
    }
}

/// Hands each named root inside a folder around roots to that folder's
/// unit, which measures it on the way so the folder is dated by what
/// changed inside its caches too.
fn hand_named_roots_to_their_folders(layout: &Layout, units: &mut Vec<Unit>) {
    let around: Vec<String> = units.iter().filter(|u| u.around_roots).map(|u| key(&u.path)).collect();
    let mut held: Vec<Vec<(PathBuf, CategoryId)>> = vec![Vec::new(); around.len()];
    units.retain(|unit| {
        let unit_key = key(&unit.path);
        if unit.around_roots || !layout.is_named_root(&unit_key) {
            return true;
        }
        match around.iter().position(|folder| inside(&unit_key, folder)) {
            Some(at) => {
                held[at].push((unit.path.clone(), unit.category));
                false
            }
            None => true,
        }
    });
    let mut held = held.into_iter();
    for unit in units.iter_mut().filter(|u| u.around_roots) {
        unit.held = held.next().unwrap_or_default();
    }
}

/// The threads that list folders, twice as many as the processors (at
/// least 4, at most 16). Listing a folder Windows has not cached yet, as on
/// the first scan after starting the PC, mostly waits on the disk: more
/// threads keep more requests in flight. Once everything is cached the
/// processors are the limit, and more threads than this only queue for the
/// same locks inside Windows. None when the threads cannot be made: the
/// work then runs on rayon's shared threads.
fn walkers() -> Option<&'static rayon::ThreadPool> {
    static POOL: OnceLock<Option<rayon::ThreadPool>> = OnceLock::new();
    POOL.get_or_init(|| {
        let threads = std::thread::available_parallelism().map_or(4, |n| n.get() * 2).clamp(4, 16);
        rayon::ThreadPoolBuilder::new().num_threads(threads).thread_name(|i| format!("spacehound-walker-{i}")).build().ok()
    })
    .as_ref()
}

/// Runs `work` on the [`walkers`], so every folder it measures in parallel does too.
fn on_walkers<R: Send>(work: impl FnOnce() -> R + Send) -> R {
    match walkers() {
        Some(pool) => pool.install(work),
        None => work(),
    }
}

/// Starts measuring a drive on background threads. A real drive's finished
/// scan is kept (see [`saved`]) so the apps can open with it next time.
pub fn start_scan(layout: &Layout) -> ScanHandle {
    let handle = ScanHandle::new();
    let layout = layout.clone();
    let worker = handle.clone();
    std::thread::spawn(move || on_walkers(|| run(&layout, &worker)));
    handle
}

fn run(layout: &Layout, handle: &ScanHandle) {
    let started = Instant::now();
    let space = disk_space(&layout.drive);
    let past = if layout.remembers_scans() { history::last_scan(layout.drive.letter) } else { None };
    handle.update(|s| {
        s.space = space;
        s.past = past;
    });

    let largest = Largest::default();
    let mut units = Vec::new();
    let mut roots = layout.roots.clone();
    roots.sort_by_key(|r| r.category.index());
    for root in &roots {
        if handle.cancelled() {
            return;
        }
        // A named root is one item ("CapCut cache"), unless roots lie inside it.
        if root.name.is_some() && !layout.holds_root(&key(&root.path)) {
            units.push(Unit::new(root.path.clone(), root.category, false));
            continue;
        }
        let current = root.path.to_string_lossy().into_owned();
        handle.update(|s| s.current = current);
        expand(layout, handle, &root.path, root.category, root.hidden, &largest, &mut units);
    }
    hand_named_roots_to_their_folders(layout, &mut units);

    units.par_iter().for_each(|unit| {
        if handle.cancelled() {
            return;
        }
        // Developer folders are looked for among your own files only: the
        // node_modules inside an app or an editor extension is part of it.
        let noted = (unit.category == CategoryId::Documents).then(|| Mutex::new(Vec::new()));
        let notes = Notes { developer: noted.as_ref(), ..Notes::files(&largest, unit.category) };
        let (measure, mut inner) = if unit.around_roots {
            let around = measure_without_roots(&unit.path, layout, &unit.held, &handle.cancel, notes);
            (around.measure, around.inner)
        } else {
            (measure_noting(&unit.path, &handle.cancel, notes), Vec::new())
        };
        // Held roots the walk did not reach (behind a link, or a folder it
        // could not read) are measured as their own units would have been.
        for (path, category) in &unit.held {
            if !inner.iter().any(|i| i.path == *path) {
                let measure = measure_dir(path, &handle.cancel, Notes::files(&largest, *category));
                inner.push(Inner { path: path.clone(), category: *category, measure });
            }
        }
        if handle.cancelled() {
            return;
        }
        crate::browse::remember_newest(&unit.path, measure.newest);
        for root in &inner {
            crate::browse::remember_newest(&root.path, root.measure.newest);
        }
        let found = noted.and_then(|n| n.into_inner().ok()).unwrap_or_default();
        let current = unit.path.to_string_lossy().into_owned();
        handle.update(|s| {
            s.current = current;
            s.developer.extend(found);
            s.count(&unit.path, unit.category, &measure);
            for root in &inner {
                s.count(&root.path, root.category, &root.measure);
            }
        });
    });
    if handle.cancelled() {
        return;
    }

    // Whatever the drive reports as used beyond what was measured belongs to
    // Windows: the system itself, restore points, and folders this account
    // may not read.
    let after = disk_space(&layout.drive);
    let mut measured = 0;
    let mut kept = None;
    handle.update(|s| {
        if after.total > 0 {
            s.space = after;
        }
        measured = s.measured;
        let rest = s.unmeasured();
        s.sizes[CategoryId::System.index()] += rest;
        s.current.clear();
        s.largest = largest.take();
        if layout.remembers_scans() {
            kept = Some(SavedScan::new(s, layout.drive.letter, saved::now_ms()));
        }
    });
    // Kept before the scan says it is done: `spacehound --json` exits the
    // moment it is, which would stop this thread halfway through writing.
    if let Some(kept) = kept {
        history::remember_scan(layout.drive.letter, PastScan { seconds: started.elapsed().as_secs_f64(), bytes: measured });
        // Before the drive's last scan is replaced: it may be the one to compare with.
        let before = growth::compare_with(&layout.drive, &kept).map(Arc::new);
        saved::save(&layout.drive, &kept);
        handle.update(|s| s.before = before);
    }
    handle.update(|s| s.phase = Phase::Done);
}

/// Lists a folder: loose files are counted at once, each subfolder is queued
/// to be measured. Subfolders that hold another root are opened instead, so
/// the inner root is not counted twice.
fn expand(
    layout: &Layout,
    handle: &ScanHandle,
    path: &Path,
    category: CategoryId,
    hidden: Option<CategoryId>,
    largest: &Largest,
    units: &mut Vec<Unit>,
) {
    if handle.cancelled() {
        return;
    }
    let parent = key(path);
    let mut files = Vec::new();
    let mut inner = Vec::new();
    let listed = list_dir(path, |entry| {
        if entry.is_link() {
            return;
        }
        let child = entry.path_in(path);
        let child_key = key(&child);
        if layout.is_root(&child_key) || layout.skip(&child_key) {
            return;
        }
        let Some(kind) = layout.place(&parent, &name(&child), category, hidden) else { return };
        if entry.is_dir() {
            if layout.holds_only_named_roots(&child_key) {
                // An app folder around its caches: still one item, without them.
                units.push(Unit::new(child, kind, true));
            } else if layout.holds_root(&child_key) {
                inner.push((child, kind));
            } else {
                units.push(Unit::new(child, kind, false));
            }
        } else {
            let bytes = entry.bytes();
            largest.offer(bytes, kind, || child.clone());
            if bytes > 0 {
                files.push((kind, Item { path: child, size: bytes, dir: false }));
            }
        }
    });
    if let Err(error) = listed {
        if error.kind() == ErrorKind::PermissionDenied && category != CategoryId::System {
            handle.update(|s| s.blocked.push(path.to_path_buf()));
        }
        return;
    }
    for (child, kind) in inner {
        expand(layout, handle, &child, kind, None, largest, units);
    }
    if !files.is_empty() {
        handle.update(|s| {
            for (kind, item) in files {
                s.add(kind, item.size);
                s.items[kind.index()].push(item);
            }
        });
    }
}

/// Measures one category again, after something was removed from it.
pub fn measure(category: CategoryId, layout: &Layout) -> u64 {
    let cancel = AtomicBool::new(false);
    on_walkers(|| layout.roots_of(category).map(|root| dir_size(&root.path, &cancel).bytes).sum())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_only_the_drives_looked_at_last() {
        let mut scans = RecentScans::default();
        let scan = |measured| ScanSnapshot { measured, ..ScanSnapshot::default() };
        assert_eq!(scans.insert("C:".into(), scan(1)), None);
        assert_eq!(scans.insert("D:".into(), scan(2)), None);
        assert_eq!(scans.insert("E:".into(), scan(3)), None);
        // Looking at C: again makes it the newest.
        assert_eq!(scans.insert("C:".into(), scan(4)), None);
        assert_eq!(scans.insert("F:".into(), scan(5)), Some("D:".into()), "the one looked at longest ago goes");
        assert!(!scans.contains_key("D:"));
        assert_eq!(scans.get("C:").map(|s| s.measured), Some(4));
        assert_eq!(scans.get("F:").map(|s| s.measured), Some(5));
        scans.clear();
        assert!(!scans.contains_key("C:"));
    }

    #[test]
    fn what_is_kept_is_not_counted_as_clearable() {
        let base = PathBuf::from(r"C:\t");
        let item = |name: &str, size| Item { path: base.join(name), size, dir: true };
        let caches = CategoryId::Caches;
        let mut scan = ScanSnapshot::default();
        scan.items[caches.index()] = vec![item("a", 700), item("b", 200)];
        scan.sizes[caches.index()] = 1000;
        let plain = crate::test_util::layout(&base, vec![], vec![]);
        assert_eq!(scan.clearable(caches, &plain), 1000);
        // Kept inside an item: the whole item stays, so none of it counts.
        let mut kept = crate::kept::Kept::default();
        kept.add(&base.join(r"a\models")).unwrap();
        assert_eq!(scan.clearable(caches, &plain.with_kept(kept)), 300);
    }

    /// Every way the scan reaches a file: loose in a root, in a folder, in a
    /// project's node_modules, in an app folder around its cache, and in
    /// the cache itself.
    #[test]
    fn finds_the_largest_files_wherever_they_are() {
        use crate::layout::Root;
        use crate::test_util::{junction, layout, temp_folder};
        let base = temp_folder("scan-largest");
        let file = |path: &str, mb: u64| {
            let path = base.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            // Sized without writing it all.
            fs::File::create(&path).unwrap().set_len(mb * 1_000_000 + 1).unwrap();
            path
        };
        let wanted = vec![
            (file("docs\\loose.iso", 9), CategoryId::Documents),
            (file("docs\\work\\a\\b\\film.mp4", 8), CategoryId::Documents),
            (file("docs\\shop\\node_modules\\x\\big.node", 7), CategoryId::Documents),
            (file("apps\\tool\\Cache\\data_1", 6), CategoryId::Caches),
            (file("apps\\tool\\tool.dll", 5), CategoryId::Apps),
            (file("apps\\tool\\sub\\other.dll", 4), CategoryId::Apps),
            (file("apps\\plain.msi", 3), CategoryId::Apps),
        ];
        file("docs\\small.txt", 0);
        file("outside\\linked.bin", 50);
        junction(&base.join("docs\\link"), &base.join("outside"));
        let roots = vec![
            Root::new(base.join("docs"), CategoryId::Documents),
            Root::new(base.join("apps"), CategoryId::Apps),
            Root::named(base.join("apps\\tool\\Cache"), CategoryId::Caches, "Tool cache"),
        ];
        let mut scan = start_scan(&layout(&base, roots, vec![])).wait();
        let found: Vec<_> = scan.largest.iter().map(|f| (f.path.clone(), f.category)).collect();
        assert_eq!(found, wanted, "each once, in the category it counts in, none through a link");
        scan.forget_largest(&base.join("APPS\\tool"));
        assert_eq!(scan.largest.len(), 4);
        crate::browse::forget_sizes(&base);
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn keeps_only_the_largest_files() {
        let largest = Largest::default();
        for i in 0..5_000u64 {
            // In no order.
            let size = LARGE + (i * 7_919) % 5_000;
            largest.offer(size, CategoryId::Documents, || PathBuf::from(format!("{size}")));
        }
        assert!(largest.files.lock().unwrap().len() < 2 * LARGEST);
        let sizes: Vec<u64> = largest.take().iter().map(|f| f.size).collect();
        assert_eq!(sizes, (0..LARGEST as u64).map(|i| LARGE + 4_999 - i).collect::<Vec<_>>());
        largest.offer(LARGE - 1, CategoryId::Documents, || panic!("too small to look at"));
    }

    #[test]
    fn measures_a_folder() {
        let dir = std::env::temp_dir().join(format!("spacehound-test-{}", std::process::id()));
        fs::create_dir_all(dir.join("a").join("b")).unwrap();
        fs::write(dir.join("one.bin"), vec![0u8; 1000]).unwrap();
        fs::write(dir.join("a").join("b").join("two.bin"), vec![0u8; 3000]).unwrap();
        let measure = dir_size(&dir, &AtomicBool::new(false));
        assert_eq!(measure.bytes, 4000);
        assert!(!measure.denied);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn lists_a_named_cache_as_one_item_and_its_app_without_it() {
        use crate::layout::Root;
        use crate::test_util::{layout, set_age, temp_folder};
        let base = temp_folder("scan-named");
        let local = base.join("Local");
        let capcut = local.join("CapCut");
        let cache = capcut.join("User Data\\Cache");
        fs::create_dir_all(cache.join("Cache_Data")).unwrap();
        fs::create_dir_all(capcut.join("Apps")).unwrap();
        fs::write(cache.join("Cache_Data\\f_0001"), vec![0u8; 6_500]).unwrap();
        fs::write(cache.join("index"), vec![0u8; 500]).unwrap();
        fs::write(capcut.join("Apps\\CapCut.exe"), vec![0u8; 1_900]).unwrap();
        fs::write(capcut.join("User Data\\settings.json"), vec![0u8; 100]).unwrap();
        // A plain cache root keeps listing what is inside it.
        let temp = local.join("Temp");
        fs::create_dir_all(temp.join("WinGet")).unwrap();
        fs::write(temp.join("WinGet\\a.msi"), vec![0u8; 300]).unwrap();
        set_age(&cache.join("index"), 700);
        // Chromium writes into Cache\Cache_Data: the file is fresh, every
        // folder around it, the cache's own included, is two years old.
        let fresh = set_age(&cache.join("Cache_Data\\f_0001"), 2);
        set_age(&capcut.join("Apps\\CapCut.exe"), 700);
        set_age(&capcut.join("User Data\\settings.json"), 700);
        for dir in [&cache.join("Cache_Data"), &cache, &capcut.join("Apps"), &capcut.join("User Data"), &capcut] {
            set_age(dir, 700);
        }
        let roots = vec![
            Root::new(local.clone(), CategoryId::Apps),
            Root::named(cache.clone(), CategoryId::Caches, "CapCut cache"),
            Root::new(temp.clone(), CategoryId::Caches),
        ];
        let l = layout(&base, roots, vec![]);
        let scan = start_scan(&l).wait();
        let listed = |c: CategoryId| scan.items(c).iter().map(|i| (i.path.clone(), i.size)).collect::<Vec<_>>();
        assert_eq!(listed(CategoryId::Caches), vec![(cache.clone(), 7_000), (temp.join("WinGet"), 300)]);
        assert_eq!(listed(CategoryId::Apps), vec![(capcut.clone(), 2_000)], "CapCut once, without its cache");
        assert_eq!(scan.measured, 9_300, "nothing counted twice");
        // The app is dated by what changed inside its cache too: it was used two days ago.
        let facts = crate::browse::UsageFacts::default();
        let used = crate::browse::usage_with(std::slice::from_ref(&capcut), &facts)[&capcut];
        assert!((used.at - fresh).abs() < 60_000, "{used:?}");
        let used = crate::browse::usage_with(std::slice::from_ref(&cache), &facts)[&cache];
        assert!((used.at - fresh).abs() < 60_000, "{used:?}");
        crate::browse::forget_sizes(&base);
        fs::remove_dir_all(&base).unwrap();
    }

    /// Bytes and newest change in a folder, the plain way: `fs::read_dir`
    /// and each entry's metadata, links skipped. What the scan must agree with.
    fn plain_measure(path: &Path) -> (u64, Option<i64>) {
        let (mut bytes, mut newest) = (0, None);
        for entry in fs::read_dir(path).unwrap().flatten() {
            let md = entry.metadata().unwrap();
            if crate::sys::is_link(&md) {
                continue;
            }
            newest = newest.max(modified_ms(&md));
            if md.is_dir() {
                let (b, n) = plain_measure(&entry.path());
                bytes += b;
                newest = newest.max(n);
            } else {
                bytes += crate::sys::file_bytes(&md);
            }
        }
        (bytes, newest)
    }

    #[test]
    fn measures_as_metadata_does_and_never_follows_a_junction() {
        use crate::test_util::{junction, set_age, temp_folder, verbatim};
        let base = temp_folder("scan-same");
        let dir = base.join("tree");
        let outside = base.join("outside");
        fs::create_dir_all(&outside).unwrap();
        fs::write(outside.join("big.bin"), vec![0u8; 50_000]).unwrap();
        for i in 0..30u64 {
            let sub = dir.join(format!("d{}", i % 7)).join(format!("e{}", i % 3));
            fs::create_dir_all(&sub).unwrap();
            fs::write(sub.join(format!("f{i}.bin")), vec![0u8; (i * 37) as usize]).unwrap();
            set_age(&sub.join(format!("f{i}.bin")), 10 + i);
        }
        // Deeper than plain Windows paths allow.
        let mut deep = dir.join("deep");
        while deep.as_os_str().len() < 300 {
            deep.push("a-folder-name-of-some-length");
        }
        fs::create_dir_all(verbatim(&deep)).unwrap();
        fs::write(verbatim(&deep.join("far.bin")), vec![0u8; 999]).unwrap();
        let linked = junction(&dir.join("d0").join("link"), &outside);
        // Every folder dated now, after the last change inside it: a parent
        // lists its folders' times as Windows last wrote them down there,
        // which may trail a change made a moment ago.
        fn date_folders(dir: &Path) {
            for entry in fs::read_dir(dir).unwrap().flatten() {
                if entry.file_type().unwrap().is_dir() {
                    date_folders(&entry.path());
                    set_age(&entry.path(), 1);
                }
            }
        }
        date_folders(&dir);
        let measure = dir_size(&dir, &AtomicBool::new(false));
        let expected: u64 = (0..30u64).map(|i| i * 37).sum::<u64>() + 999;
        assert_eq!(measure.bytes, expected, "junction to 50 KB followed: {linked}");
        assert_eq!((measure.bytes, measure.newest), plain_measure(&dir));
        assert!(!measure.denied);
        fs::remove_dir_all(verbatim(&base)).unwrap();
    }

    /// Times a read-only scan of the system drive and prints what it found:
    /// `cargo test -p spacehound-core --release -- --ignored --nocapture times_a_scan`.
    /// Like the apps, it keeps the finished scan for the next start.
    #[test]
    #[ignore = "reads the whole system drive"]
    fn times_a_scan_of_the_system_drive() {
        let started = Instant::now();
        let drives = crate::drives::list_drives();
        let Some(drive) = drives.first() else { return };
        let layout = crate::layout::layout_for(drive);
        let laid_out = started.elapsed();
        let started = Instant::now();
        let scan = start_scan(&layout).wait();
        println!("layout {:.2}s · scan {:.2}s · measured {}", laid_out.as_secs_f64(), started.elapsed().as_secs_f64(), scan.measured);
        for category in CategoryId::ALL {
            println!("{:<12} {:>15}", category.name(), scan.size(category));
        }
        let started = Instant::now();
        let kept = saved::load(drive).expect("the finished scan was kept");
        println!("kept scan read in {:.1}ms · {}", started.elapsed().as_secs_f64() * 1000.0, kept.age_words(saved::now_ms()));
        assert_eq!(kept.sizes, scan.sizes);
    }

    #[test]
    fn finds_the_newest_change_deep_inside() {
        use crate::test_util::{set_age, temp_folder};
        let dir = temp_folder("newest");
        let deep = dir.join("Apps").join("7.1");
        fs::create_dir_all(&deep).unwrap();
        set_age(&dir.join("old.txt"), 800);
        let fresh = set_age(&deep.join("fresh.dat"), 2);
        set_age(&deep, 700);
        set_age(&dir.join("Apps"), 700);
        set_age(&dir, 750);
        assert_eq!(dir_size(&dir, &AtomicBool::new(false)).newest, Some(fresh));

        // A folder's own time counts inside its parent: something was added to it or taken out.
        let moved = set_age(&deep, 1);
        assert_eq!(dir_size(&dir, &AtomicBool::new(false)).newest, Some(moved));

        // An empty folder has nothing inside to date.
        let empty = dir.join("empty");
        fs::create_dir_all(&empty).unwrap();
        assert_eq!(dir_size(&empty, &AtomicBool::new(false)).newest, None);
        fs::remove_dir_all(&dir).unwrap();
    }
}
