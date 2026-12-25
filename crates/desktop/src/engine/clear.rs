//! Emptying whole categories: Caches and the Recycle Bin.

use std::path::Path;
use std::time::Duration;

use spacehound_core::categories::{CLEARABLE, CategoryId};
use spacehound_core::drives::{self, Space};
use spacehound_core::format::size;
use spacehound_core::scan::{self, Item};
use spacehound_core::{clean, t, tn};

use super::{Clearing, Engine, Job, WORTH_CLEARING};

impl Engine {
    // ---- clearing whole categories -------------------------------------------------

    /// What clearing the category would take: not what is always kept.
    pub(super) fn clearable(&self, id: CategoryId) -> u64 {
        self.layout.as_ref().map_or(0, |l| self.scan.clearable(id, l))
    }

    pub(super) fn can_clear(&self, id: CategoryId) -> bool {
        self.layout.as_ref().is_some_and(|l| l.look_only.is_none()) && id.clearable() && self.clearable(id) >= WORTH_CLEARING
    }

    /// The clearable categories worth clearing now, in the order they are suggested.
    pub(super) fn safe_ids(&self) -> Vec<CategoryId> {
        if !self.fresh() {
            return Vec::new();
        }
        CLEARABLE.into_iter().filter(|id| self.can_clear(*id)).collect()
    }

    pub(super) fn start_clear(&mut self, ids: Vec<CategoryId>) {
        let Some(layout) = self.layout.clone() else { return };
        self.stop_listing();
        self.drop_culprit_work();
        self.clearing = Some(Clearing {
            left: ids.clone(),
            current: String::new(),
            before: self.scan.sizes,
            original: self.scan.clone(),
            unmeasured: self.scan.unmeasured(),
            done: Vec::new(),
        });
        self.note = None;
        self.result = None;
        // What clearing takes cannot be removed again from the basket.
        let cleared: Vec<CategoryId> = self.basket.iter().map(|p| self.removal_category(&p.item.path, p.shown)).collect();
        let mut kept = cleared.iter().map(|c| !ids.contains(c));
        self.basket.retain(|_| kept.next().unwrap_or(true));
        self.selected = ids[0];
        self.largest = false;
        self.reset_view();
        let known: Vec<(CategoryId, Vec<Item>)> = ids.iter().map(|id| (*id, self.scan.items(*id).to_vec())).collect();
        let tx = self.jobs_tx.clone();
        let demo = self.demo;
        let dry_run = self.dry_run;
        std::thread::spawn(move || {
            for (id, known) in known {
                // The demo clears what its made-up scan lists; nothing is read.
                let items: Vec<Item> = if demo {
                    known.into_iter().filter(|i| !layout.kept().touches(&i.path)).collect()
                } else {
                    clean::plan(id, &known, &layout)
                };
                let mut skipped = Vec::new();
                if demo {
                    for item in &items {
                        std::thread::sleep(Duration::from_millis(70));
                        let _ = tx.send(Job::CleanProgress { id, path: item.path.clone(), freed: item.size });
                    }
                } else {
                    let progress = tx.clone();
                    let result = clean::clean(id, &items, &layout, dry_run, |path, freed| {
                        let _ = progress.send(Job::CleanProgress { id, path: path.to_path_buf(), freed });
                    });
                    skipped = result.skipped.iter().map(|s| s.why).collect();
                }
                // Replace the running estimate with what is actually on disk now.
                let (left, space) = if demo || dry_run {
                    (None, None)
                } else {
                    (Some(scan::measure(id, &layout)), Some(drives::disk_space(&layout.drive)))
                };
                let _ = tx.send(Job::CleanDone { id, skipped, left, space });
            }
        });
    }

    pub(super) fn clean_progress(&mut self, id: CategoryId, path: &Path, freed: u64) {
        let Some(clearing) = &mut self.clearing else { return };
        clearing.current = path.to_string_lossy().into_owned();
        let ci = id.index();
        let taken = freed.min(self.scan.sizes[ci]);
        self.scan.sizes[ci] -= taken;
        if !self.dry_run || self.demo {
            self.scan.measured = self.scan.measured.saturating_sub(taken);
        }
        if self.demo {
            let simulated = taken.min(self.scan.space.used);
            self.scan.space.used -= simulated;
            self.scan.space.available += simulated;
        }
    }

    pub(super) fn clean_done(&mut self, id: CategoryId, skipped: Vec<&'static str>, left: Option<u64>, space: Option<Space>) {
        let dry_run = self.dry_run && !self.demo;
        let ci = id.index();
        let Some(clearing) = &mut self.clearing else { return };
        if let Some(left) = left {
            let old = self.scan.sizes[ci];
            self.scan.measured = (self.scan.measured as i128 + left as i128 - old as i128).max(0) as u64;
            self.scan.sizes[ci] = left;
            if let Some(space) = space.filter(|s| s.total > 0) {
                self.scan.space = space;
            }
            let now = self.scan.unmeasured();
            let diff = now as i128 - clearing.unmeasured as i128;
            clearing.unmeasured = now;
            let system = &mut self.scan.sizes[CategoryId::System.index()];
            *system = (*system as i128 + diff).max(0) as u64;
        }
        let freed = clearing.before[ci].saturating_sub(self.scan.sizes[ci]);
        if !dry_run {
            // What is always kept is still there.
            let layout = self.layout.as_ref();
            self.scan.items[ci].retain(|i| layout.is_some_and(|l| l.kept().touches(&i.path)));
            self.scan.largest.retain(|f| f.category != id || layout.is_some_and(|l| l.kept().touches(&f.path)));
            self.freed += freed;
            if id == CategoryId::Trash {
                self.binned = false;
            }
        }
        let mut sentence = if dry_run {
            t!("note.would_clear", name = id.name(), size = size(freed))
        } else {
            t!("note.cleared", name = id.name(), size = size(freed))
        };
        if !skipped.is_empty() {
            let count = skipped.len();
            let mut whys = skipped;
            whys.sort_unstable();
            whys.dedup();
            sentence += " ";
            sentence += &tn!("note.left_alone", count, whys = whys.join(", "));
        }
        clearing.done.push(sentence);
        clearing.left.retain(|c| *c != id);
        if !clearing.left.is_empty() {
            return;
        }

        let Some(clearing) = self.clearing.take() else { return };
        if dry_run {
            self.scan = clearing.original;
        }
        self.keep_scan();
        let prefix = if dry_run {
            format!("{} ", t!("note.dry_nothing_deleted"))
        } else if self.demo {
            format!("{} ", t!("note.demo_nothing_changed"))
        } else {
            String::new()
        };
        self.say(format!("{prefix}{}", clearing.done.join(" ")));
        self.dirty = true;
    }
}

/// "all caches", "everything in the Recycle Bin".
pub(super) fn what_it_clears(id: CategoryId) -> &'static str {
    match id {
        CategoryId::Trash => t!("confirm.all_bin"),
        _ => t!("confirm.all_caches"),
    }
}
