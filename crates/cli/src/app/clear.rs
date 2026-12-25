//! Emptying a whole category: Caches and the Recycle Bin.

use std::path::Path;
use std::time::Duration;

use spacehound_core::categories::{CLEARABLE, CategoryId};
use spacehound_core::drives::{self, Space};
use spacehound_core::format::size;
use spacehound_core::scan::{self, Item, Phase};
use spacehound_core::{clean, demo, t, tn};

use super::{Action, App, Confirm, Job, Pane, WORTH_CLEARING, refreshing};

impl App {
    // ---- clearing a whole category -------------------------------------------------

    /// The next thing worth clearing, or None.
    pub fn suggestion(&self) -> Option<CategoryId> {
        if let Some(action) = &self.action {
            return Some(action.id);
        }
        if !self.settled() {
            return None;
        }
        CLEARABLE.into_iter().find(|id| self.clearable(*id) >= WORTH_CLEARING)
    }

    /// What clearing the category would take: not what is always kept.
    pub fn clearable(&self, id: CategoryId) -> u64 {
        self.layout.as_ref().map_or(0, |l| self.scan.clearable(id, l))
    }

    pub fn can_clear(&self, id: CategoryId) -> bool {
        self.worth_clearing(id) && self.saved.is_none()
    }

    /// True when the category is one that is cleared as a whole and holds
    /// enough to bother, whether or not it can be cleared right now.
    pub fn worth_clearing(&self, id: CategoryId) -> bool {
        self.layout.as_ref().is_some_and(|l| l.look_only.is_none()) && id.clearable() && self.clearable(id) >= WORTH_CLEARING
    }

    /// First press arms, a second press within a few seconds clears.
    pub fn press(&mut self, id: CategoryId) {
        if self.saved.is_some() && self.worth_clearing(id) {
            self.note = Some(refreshing().into());
            return;
        }
        if self.action.is_some() || self.removing.is_some() || self.scan.phase != Phase::Done || !self.can_clear(id) {
            return;
        }
        if self.confirm == Some(Confirm::Category(id)) {
            self.confirm = None;
            self.start_clean(id);
            return;
        }
        self.arm(Confirm::Category(id));
    }

    fn start_clean(&mut self, id: CategoryId) {
        let Some(layout) = self.layout.clone() else { return };
        self.stop_listing();
        self.drop_culprit_work();
        self.action = Some(Action { id, current: String::new(), before: self.scan.size(id), original: self.scan.clone() });
        self.note = None;
        self.hover = None;
        self.selected = id;
        self.largest = false;
        self.reset_view();
        let tx = self.jobs_tx.clone();
        let demo = self.opts.demo;
        let known = self.scan.items(id).to_vec();
        std::thread::spawn(move || {
            let items = if demo { demo::demo_plan(id, &layout) } else { clean::plan(id, &known, &layout) };
            let _ = tx.send(Job::Planned { id, items });
        });
    }

    pub(super) fn clean_queue_ready(&mut self, id: CategoryId, items: Vec<Item>) {
        let Some(layout) = self.layout.clone() else { return };
        self.clean_queue = Some(items.clone());
        let tx = self.jobs_tx.clone();
        let demo = self.opts.demo;
        let dry_run = self.opts.dry_run;
        std::thread::spawn(move || {
            let mut skipped = Vec::new();
            if demo {
                for item in &items {
                    std::thread::sleep(Duration::from_millis(70));
                    let _ = tx.send(Job::CleanProgress { path: item.path.clone(), freed: item.size });
                }
            } else {
                let progress_tx = tx.clone();
                let result = clean::clean(id, &items, &layout, dry_run, |path, freed| {
                    let _ = progress_tx.send(Job::CleanProgress { path: path.to_path_buf(), freed });
                });
                skipped = result.skipped.iter().map(|s| s.why).collect();
            }
            // Replace the running estimate with what is actually on disk now.
            let (left, space) =
                if demo || dry_run { (None, None) } else { (Some(scan::measure(id, &layout)), Some(drives::disk_space(&layout.drive))) };
            let _ = tx.send(Job::CleanDone { id, skipped, left, space });
        });
    }

    pub(super) fn clean_progress(&mut self, path: &Path, freed: u64) {
        let Some(action) = &mut self.action else { return };
        action.current = path.to_string_lossy().into_owned();
        let ci = action.id.index();
        let taken = freed.min(self.scan.sizes[ci]);
        self.scan.sizes[ci] -= taken;
        if !self.opts.dry_run || self.opts.demo {
            self.scan.measured = self.scan.measured.saturating_sub(taken);
        }
        if self.opts.demo {
            let simulated = taken.min(self.scan.space.used);
            self.scan.space.used -= simulated;
            self.scan.space.available += simulated;
        }
    }

    pub(super) fn clean_done(&mut self, id: CategoryId, skipped: Vec<&'static str>, left: Option<u64>, space: Option<Space>) {
        let Some(action) = self.action.take() else { return };
        self.clean_queue = None;
        let dry_run = self.opts.dry_run && !self.opts.demo;
        let ci = id.index();
        if let Some(left) = left {
            let old = self.scan.sizes[ci];
            self.scan.measured = (self.scan.measured as i128 + left as i128 - old as i128).max(0) as u64;
            self.scan.sizes[ci] = left;
            if let Some(space) = space.filter(|s| s.total > 0) {
                self.scan.space = space;
            }
            let diff = self.scan.unmeasured() as i128 - action.original.unmeasured() as i128;
            let system = &mut self.scan.sizes[CategoryId::System.index()];
            *system = (*system as i128 + diff).max(0) as u64;
        }
        let freed = action.before.saturating_sub(self.scan.sizes[ci]);
        if dry_run {
            self.scan = action.original;
        } else {
            // What is always kept is still there.
            let layout = self.layout.as_ref();
            self.scan.items[ci].retain(|i| layout.is_some_and(|l| l.kept().touches(&i.path)));
            self.scan.largest.retain(|f| f.category != id || layout.is_some_and(|l| l.kept().touches(&f.path)));
            self.freed += freed;
            // Cleared along with the rest.
            self.marks.retain(|m| m.category != id);
        }
        let mut note = if dry_run {
            t!("note.would_clear", name = id.name(), size = size(freed))
        } else {
            t!("note.cleared", name = id.name(), size = size(freed))
        };
        if !skipped.is_empty() {
            let count = skipped.len();
            let mut whys = skipped;
            whys.sort_unstable();
            whys.dedup();
            note += " ";
            note += &tn!("note.left_alone", count, whys = whys.join(", "));
        }
        if let Some(drive) = self.drives.get(self.drive) {
            self.scans.insert(drive.id.clone(), self.scan.clone());
        }
        self.note = Some(note);
        self.pane = Pane::Sidebar;
        self.touch();
    }
}
