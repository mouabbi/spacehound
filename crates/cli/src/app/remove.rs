//! Removing one item or everything marked, and what the numbers become after.
//!
//! The core checks each item again right before it goes; see `browse` and docs/SAFETY.md.

use std::path::{Path, PathBuf};
use std::time::Duration;

use spacehound_core::browse;
use spacehound_core::categories::CategoryId;
use spacehound_core::drives::{self, FreeChange, Space};
use spacehound_core::format::{gb, size};
use spacehound_core::layout::Layout;
use spacehound_core::paths::{at_or_inside, inside, key, name};
use spacehound_core::scan::{Item, Phase};
use spacehound_core::{recycle, t, tn};

use super::{App, Confirm, Job, Landed, Mark, Taken, first_line, paths_name};

impl App {
    /// What removing the item does: a cache is deleted for good wherever it
    /// is listed (CapCut's cache, opened from Apps), as moving it to the
    /// Recycle Bin would free nothing; anything else goes by its list.
    pub fn removal_category(&self, path: &Path) -> CategoryId {
        let shown = self.shown_in(path);
        self.layout.as_ref().map_or(shown, |l| browse::removal_category(path, shown, l))
    }

    /// True when removing the item deletes it for good, rather than moving it to the Recycle Bin.
    pub fn for_good(&self, path: &Path) -> bool {
        browse::deletes_for_good(self.removal_category(path))
    }

    /// "8.3 GB is in the recycle bin · c in Recycle Bin to empty it": moving
    /// something there frees nothing until the bin is emptied.
    pub fn bin_words(&self) -> String {
        t!("note.bin_holds", size = gb(self.scan.size(CategoryId::Trash)))
    }

    /// First press arms, a second press within a few seconds removes.
    pub fn remove_item(&mut self) {
        // While saved results are on screen, blocked() says why nothing goes.
        if self.action.is_some() || self.removing.is_some() || self.scan.phase != Phase::Done {
            return;
        }
        let entries = self.entries();
        let item = entries.get(self.row);
        if let Some(reason) = self.blocked(item) {
            self.note = Some(reason);
            return;
        }
        let item = item.cloned().expect("blocked() checks for an item");
        if self.confirm == Some(Confirm::Item(item.path.clone())) {
            self.confirm = None;
            self.start_remove(item);
            return;
        }
        self.arm(Confirm::Item(item.path));
    }

    fn start_remove(&mut self, item: Item) {
        let category = self.removal_category(&item.path);
        let for_good = browse::deletes_for_good(category);
        let pretend = self.pretend();
        let Some(layout) = self.layout.clone() else { return };
        self.removing = Some(item.path.clone());
        self.note = None;
        let tx = self.jobs_tx.clone();
        std::thread::spawn(move || {
            let (result, space, change) = if pretend {
                std::thread::sleep(Duration::from_millis(450));
                (Ok(Landed::Gone), None, None)
            } else {
                let before = drives::free_now(&layout.drive);
                let result = remove_one(&item, category, for_good, &layout);
                (result, Some(drives::disk_space(&layout.drive)), Some(FreeChange::since(&layout.drive, before)))
            };
            let _ = tx.send(Job::Removed { item, category, for_good, result, space, change });
        });
    }

    /// Tells what a removal did, once it is taken out of the lists.
    pub(super) fn removed(
        &mut self,
        item: Item,
        category: CategoryId,
        for_good: bool,
        landed: Landed,
        space: Option<Space>,
        change: Option<FreeChange>,
    ) {
        self.removing = None;
        let name = self.display_name(&item.path);
        if self.opts.dry_run && !self.opts.demo {
            let size = size(self.whole_size(&item));
            self.note =
                Some(if for_good { t!("note.dry_delete", name = name, size = size) } else { t!("note.dry_bin", name = name, size = size) });
            return;
        }
        let old_unmeasured = self.scan.unmeasured();
        let taken = self.take_out(&item, category, for_good, landed);
        self.settle_space(space, old_unmeasured);
        self.clamp_row();
        self.touch();
        // What the drive says, not what spacehound meant to free.
        let said = |change: Option<FreeChange>| change.map(|c| c.words(false));
        self.note = Some(match taken {
            Taken::Lost(went) => t!("note.lost", name = name, size = size(went)),
            Taken::Unsure(went) => t!("note.unsure", name = name, size = size(went)),
            // A running app holds a file or two of its cache open.
            Taken::Partly { freed, left } => match said(change) {
                Some(words) => t!("note.partly_words", size = size(freed), name = name, left = left, words = words),
                None => t!("note.partly", size = size(freed), name = name, left = left),
            },
            Taken::Done(went) if self.pretend() && for_good => t!("note.demo_deleted", name = name, size = size(went)),
            Taken::Done(went) if self.pretend() => t!("note.demo_binned", name = name, size = size(went)),
            Taken::Done(went) if for_good => match said(change) {
                Some(words) => t!("note.deleted_words", name = name, size = size(went), words = words),
                None => t!("note.deleted", name = name, size = size(went)),
            },
            Taken::Done(went) => t!("note.binned", name = name, size = size(went), bin = self.bin_words()),
        });
    }

    /// The bytes of the caches listed on their own inside a folder (a
    /// leftover app folder's old cache), which go with it. The scan lists the
    /// folder without them; a folder opened from a list counts them in.
    fn held_caches(&self, item: &Item) -> u64 {
        let item_key = key(&item.path);
        CategoryId::ALL.iter().flat_map(|c| self.scan.items(*c)).filter(|i| inside(&key(&i.path), &item_key)).map(|i| i.size).sum()
    }

    /// True when the scan lists the item itself: its size then leaves out
    /// the caches inside it, which are listed on their own.
    fn listed_whole(&self, item: &Item) -> bool {
        CategoryId::ALL.iter().any(|c| self.scan.items(*c).iter().any(|i| i.path == item.path))
    }

    /// Everything removing an item takes off the drive: the item, and the
    /// caches inside it listed on their own.
    pub fn whole_size(&self, item: &Item) -> u64 {
        if self.listed_whole(item) { item.size + self.held_caches(item) } else { item.size }
    }

    /// The category whose scan lists the item, or a folder it is in: a
    /// node_modules shown in Developer's quick wins is counted in Documents.
    fn holder(&self, path: &Path) -> Option<CategoryId> {
        let target = key(path);
        let listed = |exact: bool| {
            CategoryId::ALL
                .into_iter()
                .find(|id| self.scan.items(*id).iter().any(|i| if exact { i.path == path } else { inside(&target, &key(&i.path)) }))
        };
        listed(true).or_else(|| listed(false))
    }

    /// Takes a removed item out of every list that holds it, and shrinks the
    /// folders above it. The caches listed on their own inside it went along,
    /// so they leave their list too. A cache emptied but for what is in use
    /// stays listed, smaller.
    fn take_out(&mut self, item: &Item, category: CategoryId, for_good: bool, landed: Landed) -> Taken {
        // Moved, but not found in this account's Recycle Bin afterwards:
        // Windows deleted it for good (too big for the bin).
        let lost = !for_good && !self.pretend() && matches!(landed, Landed::Gone);
        let unsure = matches!(landed, Landed::Unsure);

        browse::forget_sizes(&item.path);
        self.scan.forget_largest(&item.path);
        let item_key = key(&item.path);
        self.culprits.retain(|path, _| {
            let path_key = key(path);
            !(path_key == item_key || inside(&item_key, &path_key))
        });

        let ci = self.holder(&item.path).unwrap_or(category).index();
        if let Landed::Partly { freed, left } = landed {
            self.shrink(item, ci, freed);
            self.scan.measured = self.scan.measured.saturating_sub(freed);
            self.freed += freed;
            return Taken::Partly { freed, left };
        }

        // Caches listed on their own inside it went with it.
        let whole = self.listed_whole(item);
        let mut inner = 0;
        for c in CategoryId::ALL {
            let list = &mut self.scan.items[c.index()];
            let bytes: u64 = list.iter().filter(|i| inside(&key(&i.path), &item_key)).map(|i| i.size).sum();
            list.retain(|i| !inside(&key(&i.path), &item_key));
            self.scan.sizes[c.index()] = self.scan.sizes[c.index()].saturating_sub(bytes);
            inner += bytes;
        }
        // Its own bytes: a folder opened from a list was measured with its caches in.
        let own = if whole { item.size } else { item.size.saturating_sub(inner) };
        let went = own + inner;

        let before = self.scan.sizes[ci];
        self.scan.items[ci].retain(|i| i.path != item.path);
        self.shrink(item, ci, own);
        let taken = before - self.scan.sizes[ci] + inner;

        // Where the item is in the Recycle Bin now; the demo makes one up.
        let in_bin = match landed {
            Landed::InBin(path) => Some(path),
            Landed::Gone if !for_good && !lost => Some(PathBuf::from("$Recycle.Bin").join(paths_name(&item.path))),
            _ => None,
        };
        if let Some(path) = in_bin {
            // Still on disk, in the Recycle Bin now.
            let trash = CategoryId::Trash.index();
            self.scan.sizes[trash] += went;
            self.scan.measured = self.scan.measured.saturating_sub(taken) + went;
            self.scan.items[trash].push(Item { path, size: went, dir: item.dir });
            self.scan.items[trash].sort_by_key(|item| std::cmp::Reverse(item.size));
        } else {
            self.scan.measured = self.scan.measured.saturating_sub(taken);
            // Where it went is unknown: the drive's free space tells the rest.
            if !unsure {
                self.freed += went;
            }
        }
        if self.opts.demo && for_good {
            let taken = went.min(self.scan.space.used);
            self.scan.space.used -= taken;
            self.scan.space.available += taken;
        }

        if !self.stack.is_empty() {
            self.children.retain(|c| c.path != item.path);
        }
        // Nothing left to mark, or to win, or to look inside, at or inside it.
        let gone = |path: &Path| at_or_inside(&key(path), &item_key);
        if self.stack.iter().any(|level| gone(&level.path)) {
            // A marked folder that was open: back to the category.
            self.stop_listing();
            self.reset_view();
        }
        self.marks.retain(|m| !gone(&m.item.path));
        self.wins.retain(|w| !gone(&w.path));
        self.scan.developer.retain(|w| !gone(&w.path));
        if lost {
            Taken::Lost(went)
        } else if unsure {
            Taken::Unsure(went)
        } else {
            Taken::Done(went)
        }
    }

    /// Takes `bytes` off an item still listed (a cache emptied but for what
    /// is in use), off its category, and off every folder above it.
    fn shrink(&mut self, item: &Item, ci: usize, bytes: u64) {
        let item_key = key(&item.path);
        let before = self.scan.sizes[ci];
        for i in &mut self.scan.items[ci] {
            if i.path == item.path || inside(&item_key, &key(&i.path)) {
                i.size = i.size.saturating_sub(bytes);
            }
        }
        self.scan.sizes[ci] = before.saturating_sub(bytes);
        // Marked items may be in other folders than the one open.
        for level in self.stack.iter_mut().filter(|level| inside(&item_key, &key(&level.path))) {
            level.size = level.size.saturating_sub(bytes);
        }
        for child in self.children.iter_mut().filter(|c| c.path == item.path) {
            child.size = child.size.saturating_sub(bytes);
        }
    }

    /// After a real removal: the drive's space as it is now, and System
    /// data, which is what the drive uses beyond what was measured.
    fn settle_space(&mut self, space: Option<Space>, old_unmeasured: u64) {
        if self.pretend() {
            return;
        }
        if let Some(space) = space.filter(|s| s.total > 0) {
            self.scan.space = space;
        }
        let now_unmeasured = self.scan.unmeasured();
        let system = &mut self.scan.sizes[CategoryId::System.index()];
        *system = (*system as i128 + now_unmeasured as i128 - old_unmeasured as i128).max(0) as u64;
    }

    // ---- marking several items ------------------------------------------------------

    pub fn is_marked(&self, path: &Path) -> bool {
        self.marks.iter().any(|m| m.item.path == path)
    }

    /// How many are marked, and their size.
    pub fn marked_total(&self) -> (usize, u64) {
        (self.marks.len(), self.marks.iter().map(|m| self.whole_size(&m.item)).sum())
    }

    /// Where the marked items go: "2 to the recycle bin, 1 deleted for good".
    pub fn marks_go(&self) -> String {
        let for_good = self.marks.iter().filter(|m| m.for_good).count();
        let to_bin = self.marks.len() - for_good;
        go_words(to_bin, for_good)
    }

    /// Marks the highlighted item, or unmarks it. Only what may be removed
    /// can be marked, and nothing twice: not a folder inside a marked one.
    pub fn toggle_mark(&mut self) {
        if self.action.is_some() || self.removing.is_some() || self.scan.phase != Phase::Done {
            return;
        }
        if self.confirm == Some(Confirm::Marked) {
            self.confirm = None;
        }
        let entries = self.entries();
        let item = entries.get(self.row);
        if let Some(at) = item.and_then(|i| self.marks.iter().position(|m| m.item.path == i.path)) {
            self.marks.remove(at);
            return;
        }
        if let Some(reason) = self.blocked(item) {
            self.note = Some(reason);
            return;
        }
        let item = item.cloned().expect("blocked() checks for an item");
        let item_key = key(&item.path);
        let name = self.display_name(&item.path);
        if let Some(outer) = self.marks.iter().find(|m| inside(&item_key, &key(&m.item.path))) {
            self.note = Some(t!("note.inside_marked", name = name, outer = outer.name));
            return;
        }
        // A folder marked takes what is inside it along.
        self.marks.retain(|m| !inside(&key(&m.item.path), &item_key));
        let category = self.removal_category(&item.path);
        self.marks.push(Mark { item, name, category, for_good: browse::deletes_for_good(category) });
    }

    /// First press arms, a second press within a few seconds removes
    /// everything marked, one after another.
    pub fn remove_marked(&mut self) {
        if self.marks.is_empty() || self.action.is_some() || self.removing.is_some() || !self.settled() {
            return;
        }
        if self.confirm == Some(Confirm::Marked) {
            self.confirm = None;
            self.start_marked();
            return;
        }
        self.arm(Confirm::Marked);
    }

    fn start_marked(&mut self) {
        let Some(layout) = self.layout.clone() else { return };
        let marks = self.marks.clone();
        let pretend = self.pretend();
        self.batch = Some((0, marks.len()));
        self.removing = marks.first().map(|m| m.item.path.clone());
        self.note = None;
        let tx = self.jobs_tx.clone();
        std::thread::spawn(move || {
            let before = (!pretend).then(|| drives::free_now(&layout.drive));
            let mut outcomes = Vec::new();
            for (done, mark) in marks.into_iter().enumerate() {
                let _ = tx.send(Job::MarkProgress { path: mark.item.path.clone(), done });
                let result = if pretend {
                    std::thread::sleep(Duration::from_millis(150));
                    Ok(Landed::Gone)
                } else {
                    remove_one(&mark.item, mark.category, mark.for_good, &layout)
                };
                outcomes.push((mark, result));
            }
            let space = (!pretend).then(|| drives::disk_space(&layout.drive));
            let change = before.map(|before| FreeChange::since(&layout.drive, before));
            let _ = tx.send(Job::MarkedDone { outcomes, space, change });
        });
    }

    pub(super) fn marked_done(&mut self, outcomes: Vec<(Mark, Result<Landed, String>)>, space: Option<Space>, change: Option<FreeChange>) {
        self.removing = None;
        self.batch = None;
        self.marks.clear();
        let dry_run = self.opts.dry_run && !self.opts.demo;
        let total = outcomes.len();
        let old_unmeasured = self.scan.unmeasured();
        let (mut bytes, mut to_bin, mut for_good) = (0, 0, 0);
        let mut failed: Vec<(String, String)> = Vec::new();
        // Caches emptied but for what is in use: done, with what stayed.
        let mut partly: Vec<(String, String)> = Vec::new();
        for (mark, result) in outcomes {
            match result {
                Ok(landed) => {
                    if mark.for_good {
                        for_good += 1;
                    } else {
                        to_bin += 1;
                    }
                    bytes += if dry_run {
                        self.whole_size(&mark.item)
                    } else {
                        match self.take_out(&mark.item, mark.category, mark.for_good, landed) {
                            Taken::Done(went) | Taken::Lost(went) | Taken::Unsure(went) => went,
                            Taken::Partly { freed, left } => {
                                partly.push((mark.name, left));
                                freed
                            }
                        }
                    };
                }
                Err(error) => failed.push((mark.name, first_line(&error).trim_end_matches('.').to_string())),
            }
        }
        if !dry_run {
            self.settle_space(space, old_unmeasured);
        }
        self.clamp_row();
        self.touch();

        let done = to_bin + for_good;
        let go = go_words(to_bin, for_good);
        if self.pretend() {
            let size = size(bytes);
            self.note = Some(if dry_run {
                t!("note.dry_remove", n = done, size = size, go = go)
            } else {
                t!("note.demo_remove", n = done, size = size, go = go)
            });
            return;
        }
        let mut parts = Vec::new();
        if done == 0 {
            parts.push(t!("note.remove_none", n = total));
        } else if failed.is_empty() {
            parts.push(tn!("note.removed_n", done, size = size(bytes)));
        } else {
            parts.push(tn!("note.removed_n_of", done, total = total, size = size(bytes)));
        }
        // What the drive says: moving to the Recycle Bin frees nothing yet.
        if let Some(change) = change.filter(|_| for_good > 0) {
            parts.push(change.words(false).trim_end_matches('.').to_string());
        }
        if to_bin > 0 {
            parts.push(self.bin_words());
        }
        if let Some((name, left)) = partly.first() {
            parts.push(t!("note.left", name = and_more(name, partly.len()), left = left));
        }
        if let Some((name, why)) = failed.first() {
            parts.push(tn!("note.not_removed", failed.len(), name = and_more(name, failed.len()), why = why.to_lowercase()));
        }
        self.note = Some(parts.join(" · ") + ".");
    }
}

/// Where marked items go: "2 to the recycle bin, 1 deleted for good".
fn go_words(to_bin: usize, for_good: usize) -> String {
    let mut parts = Vec::new();
    if to_bin > 0 {
        parts.push(t!("marks.to_bin", n = to_bin));
    }
    if for_good > 0 {
        parts.push(tn!("marks.for_good", for_good));
    }
    parts.join(", ")
}

/// "CapCut cache and 2 more", or the name alone when it is the only one.
fn and_more(name: &str, count: usize) -> String {
    if count > 1 { t!("note.and_more", name = name, n = count - 1) } else { name.to_string() }
}

/// Removes one item for real: deleted for good, or moved to the Recycle Bin.
/// Checked again right before, as the list may be minutes old: it must
/// still be there, and still be something spacehound may remove.
fn remove_one(item: &Item, category: CategoryId, for_good: bool, layout: &Layout) -> Result<Landed, String> {
    if std::fs::symlink_metadata(&item.path).is_err() {
        return Err(t!("error.gone").into());
    }
    if let Some(why) = browse::cannot_remove(&item.path, layout) {
        return Err(why);
    }
    if for_good {
        return browse::delete_for_good(&item.path, category, layout).map(|done| {
            let left = done.left_words().unwrap_or_default();
            match done {
                browse::Deleted::All => Landed::Gone,
                browse::Deleted::Partly { freed, .. } => Landed::Partly { freed, left },
            }
        });
    }
    browse::move_to_recycle_bin(&item.path, layout).map(|_| {
        // The first thing moved on a drive creates its bin folder, so look again.
        let bin = layout.roots_of(CategoryId::Trash).next().map(|r| r.path.clone());
        match bin.or_else(|| recycle::bin_folder(&layout.drive.root)) {
            Some(bin) => find_in_bin(&item.path, &bin).map_or(Landed::Gone, Landed::InBin),
            None => Landed::Unsure,
        }
    })
}

/// After moving something to the Recycle Bin, finds the `$R` item it became,
/// so it can be listed (and removed for good) right away. When several came
/// from the same place, the newest is the one just moved.
fn find_in_bin(original: &Path, bin: &Path) -> Option<PathBuf> {
    let target = key(original);
    std::fs::read_dir(bin)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| name(p).starts_with("$R"))
        // Read afresh: Windows may have reused the name of an item deleted earlier.
        .filter(|p| recycle::read_original_path(p).is_some_and(|o| key(&o) == target))
        .max_by_key(|p| deleted_at(p))
}

/// When an item went into the Recycle Bin, as a FILETIME: from its `$I`
/// record, else from the item's own modification time.
fn deleted_at(item: &Path) -> i64 {
    recycle::deleted_at(item).unwrap_or_else(|| {
        let modified = std::fs::symlink_metadata(item).and_then(|md| md.modified()).ok();
        let since_1970 = modified.and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).unwrap_or_default();
        // FILETIME counts 100-nanosecond steps from 1601.
        (since_1970.as_secs() as i64 + 11_644_473_600) * 10_000_000 + i64::from(since_1970.subsec_nanos() / 100)
    })
}
