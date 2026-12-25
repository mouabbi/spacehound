//! What may be removed, removing it, and what the numbers become after.
//!
//! The core checks each item again right before it goes; see `browse` and docs/SAFETY.md.

use std::path::{Path, PathBuf};
use std::time::Duration;

use spacehound_core::apps::Uninstaller;
use spacehound_core::browse;
use spacehound_core::categories::CategoryId;
use spacehound_core::classify::Verdict;
use spacehound_core::drives::{self, FreeChange, Space};
use spacehound_core::format::size;
use spacehound_core::layout::Layout;
use spacehound_core::paths::{at_or_inside, inside, key};
use spacehound_core::scan::Item;
use spacehound_core::{recycle, t};

use super::tools::Tool;
use super::{Engine, Fate, Fix, Job, Landed, capitalize};

impl Engine {
    // ---- acting on one item -------------------------------------------------------

    /// Why an item on screen cannot be removed, or None.
    pub(super) fn blocked(&self, item: &Item) -> Option<String> {
        self.blocked_in(item, self.shown_in(&item.path))
    }

    /// Why an item listed in a category cannot be removed, or None.
    pub(super) fn blocked_in(&self, item: &Item, category: CategoryId) -> Option<String> {
        let Some(layout) = &self.layout else { return Some(t!("note.still_working").into()) };
        if let Some(why) = &layout.look_only {
            return Some(capitalize(why) + ".");
        }
        if category == CategoryId::System {
            return Some(t!("refuse.system_data").into());
        }
        if self.demo {
            // The made-up PC's folders are not on this one; go by the label instead.
            let label = self.label_in(item, category);
            let system = (label.verdict == Verdict::System).then(|| capitalize(&label.reason) + ".");
            return system.or_else(|| layout.kept().refusal(&key(&item.path)).map(str::to_string));
        }
        browse::cannot_remove(&item.path, layout)
    }

    /// How an item listed in a category is removed: a cache is deleted for
    /// good even when it is shown in another list (CapCut's cache, opened
    /// from Apps), as the Recycle Bin would free nothing.
    pub(super) fn removal_category(&self, path: &Path, shown: CategoryId) -> CategoryId {
        self.layout.as_ref().map_or(shown, |l| browse::removal_category(path, shown, l))
    }

    pub(super) fn deletes_for_good(&self, path: &Path, shown: CategoryId) -> bool {
        browse::deletes_for_good(self.removal_category(path, shown))
    }

    /// What answers a refusal that sends the person to Settings › Apps: the
    /// app's own uninstaller when the item is one app, else Settings › Apps.
    pub(super) fn fix_for(&self, item: &Item, why_not: &str) -> Option<Fix> {
        if !why_not.to_lowercase().contains(&t!("uninstall.settings").to_lowercase()) {
            return None;
        }
        match self.uninstaller(item) {
            Some(app) => Some(Fix::Uninstall(app)),
            None => Some(Fix::Open(Tool::Apps)),
        }
    }

    /// The one app whose folder this is or holds, with its uninstaller.
    fn uninstaller(&self, item: &Item) -> Option<Uninstaller> {
        let apps = self.layout.as_ref()?.uninstallers_in(&item.path);
        let first = apps.first()?;
        apps.iter().all(|a| a.name == first.name).then(|| first.clone())
    }

    /// Moves to the Recycle Bin or deletes for good, on a background thread.
    /// The core checks once more, right before acting, that the item may go.
    pub(super) fn start_remove(&mut self, item: Item, shown: CategoryId) {
        let category = self.removal_category(&item.path, shown);
        let for_good = browse::deletes_for_good(category);
        let pretend = self.pretend();
        let Some(layout) = self.layout.clone() else { return };
        self.removing = Some(item.path.clone());
        self.removing_for_good = for_good;
        self.note = None;
        self.result = None;
        let tx = self.jobs_tx.clone();
        std::thread::spawn(move || {
            let (result, space, free) = if pretend {
                std::thread::sleep(Duration::from_millis(450));
                (Ok(Landed::Gone), None, None)
            } else {
                let before = drives::free_now(&layout.drive);
                let result = remove_now(&item.path, category, &layout);
                (result, Some(drives::disk_space(&layout.drive)), Some(FreeChange::since(&layout.drive, before)))
            };
            let _ = tx.send(Job::Removed { item, shown, for_good, result, space, free });
        });
    }

    /// Takes a removed item out of every list that holds it, shrinks the
    /// folders above it, and says what happened.
    pub(super) fn removed(
        &mut self,
        item: Item,
        shown: CategoryId,
        for_good: bool,
        landed: Landed,
        space: Option<Space>,
        free: Option<FreeChange>,
    ) {
        self.removing = None;
        let name = self.display_name(&item.path);
        if self.dry_run && !self.demo {
            let size = size(item.size);
            self.say(if for_good {
                t!("note.dry_delete_nothing", name = name, size = size)
            } else {
                t!("note.dry_bin_nothing", name = name, size = size)
            });
            return;
        }
        let old_unmeasured = self.scan.unmeasured();
        let (fate, went) = self.account(&item, shown, for_good, landed);
        self.take_space(space, old_unmeasured);
        let amount = size(went);
        // What the drive itself says now, when it said anything.
        let change = free.map(|f| format!(" {}", f.words(false))).unwrap_or_default();
        let text = match fate {
            Fate::Lost => t!("note.lost", name = name, size = amount) + &change,
            Fate::Unsure => t!("note.unsure", name = name, size = amount),
            // A running app holds a file or two of its cache open.
            Fate::Partly { freed, left } => t!("note.partly", size = size(freed), name = name, left = left) + &change,
            _ if self.demo && for_good => t!("note.demo_deleted", name = name, size = amount),
            _ if self.demo => t!("note.demo_binned", name = name, size = amount),
            Fate::Gone => t!("note.deleted", name = name, size = amount) + &change,
            // The banner about the Recycle Bin says the rest.
            Fate::InBin => t!("note.binned_short", name = name, size = amount),
        };
        self.say(text);
    }

    /// The bytes of the caches listed on their own inside a folder (a
    /// leftover app folder's old cache), which go with it. The scan lists the
    /// folder without them; a folder opened from a list counts them in.
    pub(super) fn held_caches(&self, item: &Item) -> u64 {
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
    pub(super) fn whole_size(&self, item: &Item) -> u64 {
        if self.listed_whole(item) { item.size + self.held_caches(item) } else { item.size }
    }

    /// Takes a removed item out of the scan's lists, the basket and the
    /// quick wins, and shrinks the folders above it. Puts it in the Recycle
    /// Bin's list when it went there. The caches listed on their own inside
    /// it went along, so they leave their list too. Returns where it ended
    /// up, and how many bytes went with it.
    pub(super) fn account(&mut self, item: &Item, shown: CategoryId, for_good: bool, landed: Landed) -> (Fate, u64) {
        let name = self.display_name(&item.path);
        // Moved, but not found in this account's Recycle Bin afterwards:
        // Windows deleted it for good (too big for the bin).
        let fate = match &landed {
            Landed::InBin(_) => Fate::InBin,
            Landed::Unsure => Fate::Unsure,
            Landed::Partly { freed, left } => Fate::Partly { freed: *freed, left: left.clone() },
            Landed::Gone if for_good => Fate::Gone,
            Landed::Gone if self.pretend() => Fate::InBin,
            Landed::Gone => Fate::Lost,
        };
        browse::forget_sizes(&item.path);
        self.scan.forget_largest(&item.path);
        let item_key = key(&item.path);
        self.culprits.retain(|path, _| {
            let path_key = key(path);
            !(path_key == item_key || inside(&item_key, &path_key))
        });
        // The list that holds the item itself, else the one it was shown in (it is inside one of its folders).
        let held = CategoryId::ALL.into_iter().find(|c| self.scan.items(*c).iter().any(|i| i.path == item.path)).unwrap_or(shown);
        let ci = held.index();
        if let Fate::Partly { freed, .. } = fate {
            self.shrink(item, ci, freed);
            self.scan.measured = self.scan.measured.saturating_sub(freed);
            self.freed += freed;
            self.dirty = true;
            return (fate, freed);
        }

        let gone = |path: &Path| at_or_inside(&key(path), &item_key);
        self.basket.retain(|p| !gone(&p.item.path));
        self.scan.developer.retain(|f| !gone(&f.path));
        if let Some(extras) = self.extras.get_mut(&self.drives.get(self.drive).map(|d| d.id.clone()).unwrap_or_default()) {
            extras.wins.retain(|f| !gone(&f.path));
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
            Landed::Gone if fate == Fate::InBin => Some(PathBuf::from("$Recycle.Bin").join(name)),
            _ => None,
        };
        if let Some(path) = in_bin {
            // Still on disk, in the Recycle Bin now.
            let trash = CategoryId::Trash.index();
            self.scan.sizes[trash] += went;
            self.scan.measured = self.scan.measured.saturating_sub(taken) + went;
            self.scan.items[trash].push(Item { path, size: went, dir: item.dir });
            self.scan.items[trash].sort_by_key(|i| std::cmp::Reverse(i.size));
            self.binned = true;
        } else {
            self.scan.measured = self.scan.measured.saturating_sub(taken);
            if fate != Fate::Unsure {
                self.freed += went;
            }
        }
        if self.demo && fate == Fate::Gone {
            let taken = went.min(self.scan.space.used);
            self.scan.space.used -= taken;
            self.scan.space.available += taken;
        }
        self.children.retain(|c| c.path != item.path);
        self.dirty = true;
        (fate, went)
    }

    /// Takes `bytes` off an item still listed (a cache emptied but for what
    /// is in use), off its category, and off every folder above it.
    pub(super) fn shrink(&mut self, item: &Item, ci: usize, bytes: u64) {
        let item_key = key(&item.path);
        let before = self.scan.sizes[ci];
        for i in &mut self.scan.items[ci] {
            if i.path == item.path || inside(&item_key, &key(&i.path)) {
                i.size = i.size.saturating_sub(bytes);
            }
        }
        self.scan.sizes[ci] = before.saturating_sub(bytes);
        for level in &mut self.stack {
            if inside(&item_key, &key(&level.path)) {
                level.size = level.size.saturating_sub(bytes);
            }
        }
        for child in &mut self.children {
            if child.path == item.path {
                child.size = child.size.saturating_sub(bytes);
            }
        }
    }

    /// Takes the drive's space as read after removing, and moves the change
    /// in what the scan did not measure into System data.
    pub(super) fn take_space(&mut self, space: Option<Space>, old_unmeasured: u64) {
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
}

/// Removes one item the way its category is removed, right now, with the
/// core's own checks. Says where it went.
pub(super) fn remove_now(path: &Path, category: CategoryId, layout: &Layout) -> Result<Landed, String> {
    if browse::deletes_for_good(category) {
        return browse::delete_for_good(path, category, layout).map(|done| {
            let left = done.left_words().unwrap_or_default();
            match done {
                browse::Deleted::All => Landed::Gone,
                browse::Deleted::Partly { freed, .. } => Landed::Partly { freed, left },
            }
        });
    }
    browse::move_to_recycle_bin(path, layout).map(|_| {
        // The first thing moved on a drive creates its bin folder, so look again.
        let bin = layout.roots_of(CategoryId::Trash).next().map(|r| r.path.clone());
        match bin.or_else(|| recycle::bin_folder(&layout.drive.root)) {
            Some(bin) => recycle::find_moved(path, &bin).map_or(Landed::Gone, Landed::InBin),
            None => Landed::Unsure,
        }
    })
}
