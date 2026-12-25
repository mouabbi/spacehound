//! The cleanup basket: things picked from any list, removed together after
//! one confirmation that lists each of them, then a result that says what
//! the drive itself reports. Picking one item at a time and confirming each
//! is what made a real cleanup slow.
//!
//! The basket goes through the same rules as a single removal: only items
//! this side listed, none that are refused, each checked again when the
//! answer comes and once more by the core right before it goes.

use std::path::{Path, PathBuf};
use std::time::Duration;

use spacehound_core::browse;
use spacehound_core::categories::CategoryId;
use spacehound_core::drives::{self, FreeChange, Space};
use spacehound_core::format::{gb, pct, size};
use spacehound_core::paths::{inside, key, name};
use spacehound_core::recycle;
use spacehound_core::scan::Item;
use spacehound_core::{i18n, t, tn};

use super::{Ask, Confirmation, Engine, Fate, Job, Landed, NOT_LISTED, Target, UNCLEAR, first_line, remove_now};

/// Changes in free space smaller than this are other apps writing.
const NOISE: u64 = 1_000_000;

/// One thing in the basket, and the list it was picked from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Picked {
    pub item: Item,
    pub shown: CategoryId,
}

/// The basket being removed, one item after the other.
pub(super) struct Batch {
    pub total: usize,
    pub done: usize,
    pub current: PathBuf,
    /// What the scan had not measured before, to move the change into System data after.
    unmeasured: u64,
    /// Free space before, as the scan knew it: the demo's stand-in for the drive's word.
    available: u64,
    outcomes: Vec<Target>,
    /// Something went to the Recycle Bin.
    in_bin: bool,
}

/// What the last basket did, for the result screen.
#[derive(Clone, Debug)]
pub(super) struct BatchResult {
    pub id: u64,
    /// "You freed 18.2 GB".
    pub title: String,
    /// "C: is now 86% full · 70.1 GB free".
    pub line: String,
    pub items: Vec<Target>,
    /// Something went to the Recycle Bin, so its space is not back yet.
    pub in_bin: bool,
    pub notice: Option<String>,
}

impl Engine {
    /// The name of an item picked from a list: a named cache's name, or its
    /// original name in the Recycle Bin.
    fn name_in(&self, path: &Path, shown: CategoryId) -> String {
        if let Some(named) = self.layout.as_ref().and_then(|l| l.root_name(path)) {
            return named.to_string();
        }
        if shown == CategoryId::Trash && !self.demo { recycle::display_name(path) } else { name(path) }
    }

    /// The item a path from the window names: an entry on screen, or one of
    /// the quick wins while the Developer list shows them.
    fn pickable(&self, path: &str) -> Result<Picked, &'static str> {
        match self.entry(path) {
            Ok(item) => {
                let shown = self.shown_in(&item.path);
                return Ok(Picked { item, shown });
            }
            Err(UNCLEAR) => return Err(UNCLEAR),
            Err(_) => {}
        }
        if self.largest || self.selected != CategoryId::Developer || !self.stack.is_empty() {
            return Err(NOT_LISTED);
        }
        let wins = self.extras().map(|e| e.wins.as_slice()).unwrap_or_default();
        let mut found = wins.iter().filter(|w| w.path.to_string_lossy() == path);
        match (found.next(), found.next()) {
            // Found while measuring your files: removed as your files are.
            (Some(w), None) => Ok(Picked { item: Item { path: w.path.clone(), size: w.size, dir: true }, shown: CategoryId::Documents }),
            (Some(_), Some(_)) => Err(UNCLEAR),
            _ => Err(NOT_LISTED),
        }
    }

    /// Puts a listed item in the basket, or takes it out.
    pub fn pick(&mut self, path: &str, on: bool) -> Result<(), String> {
        if self.busy() {
            return self.refuse(t!("refuse.wait_removal"));
        }
        if !on {
            self.basket.retain(|p| p.item.path.to_string_lossy() != path);
            return Ok(());
        }
        // A scan kept from an earlier run may list what is gone now.
        if self.refresh.is_some() {
            return self.refuse(t!("refuse.wait_scan"));
        }
        let picked = self.pickable(path).or_else(|why| self.refuse(i18n::text(why)))?;
        if let Some(why) = self.blocked_in(&picked.item, picked.shown) {
            return self.refuse(why);
        }
        if self.basket.iter().any(|p| p.item.path == picked.item.path) {
            return Ok(());
        }
        let wanted = key(&picked.item.path);
        if self.basket.iter().any(|p| inside(&wanted, &key(&p.item.path))) {
            return self.refuse(t!("refuse.folder_in_basket"));
        }
        // What it holds goes with it.
        self.basket.retain(|p| !inside(&key(&p.item.path), &wanted));
        self.result = None;
        self.basket.push(picked);
        Ok(())
    }

    /// Empties the basket; nothing is removed.
    pub fn clear_basket(&mut self) -> Result<(), String> {
        if self.busy() {
            return self.refuse(t!("refuse.wait_removal"));
        }
        self.basket.clear();
        Ok(())
    }

    /// Forgets the basket and the last result: the drive changed or is measured again.
    pub(super) fn forget_basket(&mut self) {
        self.basket.clear();
        self.result = None;
    }

    /// What the basket takes off the drive, caches inside its folders included.
    pub(super) fn basket_total(&self) -> u64 {
        self.basket.iter().map(|p| self.whole_size(&p.item)).sum()
    }

    pub(super) fn in_basket(&self, path: &Path) -> bool {
        self.basket.iter().any(|p| p.item.path == path)
    }

    /// One line of a basket's confirmation or result.
    fn basket_target(&self, picked: &Picked, fate: String, went: &'static str, failed: bool) -> Target {
        // A Recycle Bin item's own path ($R0A1B2C) means nothing: its original name does.
        let (text, path) = if picked.shown == CategoryId::Trash {
            (format!("{} › {}", t!("cat.trash"), self.name_in(&picked.item.path, picked.shown)), false)
        } else {
            (self.short(&picked.item.path), true)
        };
        Target { text, size: size(self.whole_size(&picked.item)), path, fate: Some(fate), went, failed }
    }

    /// Checks everything in the basket can still go and hands out one
    /// confirmation for all of it.
    pub fn ask_basket(&mut self) -> Result<Confirmation, String> {
        if let Some(why) = self.not_now() {
            return self.refuse(why);
        }
        if self.basket.is_empty() {
            return self.refuse(t!("refuse.basket_empty"));
        }
        self.check_basket(&self.basket.clone())?;
        let picked = self.basket.clone();
        let (gone, binned): (Vec<&Picked>, Vec<&Picked>) = picked.iter().partition(|p| self.deletes_for_good(&p.item.path, p.shown));
        // What goes to the Recycle Bin first: it can be restored.
        let mut targets: Vec<Target> = binned.iter().map(|p| self.basket_target(p, t!("cat.trash").into(), "bin", false)).collect();
        targets.extend(gone.iter().map(|p| self.basket_target(p, t!("fate.for_good").into(), "gone", false)));
        let count = picked.len();
        let body = match (binned.len(), gone.len()) {
            (_, 0) => t!("basket.all_to_bin").into(),
            (0, _) => t!("basket.all_for_good").into(),
            (b, g) => format!("{} {}", tn!("basket.some_to_bin", b), tn!("basket.some_for_good", g)),
        };
        let title = t!("basket.title", items = tn!("basket.items", count), size = gb(self.basket_total()));
        let (notice, button) = (self.notice(), self.marked(&t!("basket.button", items = tn!("basket.items", count))));
        let for_good = !gone.is_empty();
        let token = self.hand_out(Ask::Basket(picked));
        Ok(Confirmation { token, title, targets, body, notice, button, for_good })
    }

    /// Refuses the whole basket when any item in it may not go.
    fn check_basket(&mut self, picked: &[Picked]) -> Result<(), String> {
        for p in picked {
            if let Some(why) = self.blocked_in(&p.item, p.shown) {
                let name = self.name_in(&p.item.path, p.shown);
                return self.refuse(t!("note.left", name = name, left = why));
            }
        }
        Ok(())
    }

    /// Carries out a basket confirmation, if the basket is still what was confirmed.
    pub(super) fn confirm_basket(&mut self, picked: Vec<Picked>) -> Result<(), String> {
        if picked != self.basket {
            return self.refuse(t!("refuse.basket_changed"));
        }
        self.check_basket(&picked)?;
        self.start_batch(picked);
        Ok(())
    }

    /// Removes each item on a background thread, one after the other. The
    /// core checks each once more right before it goes.
    fn start_batch(&mut self, picked: Vec<Picked>) {
        let Some(layout) = self.layout.clone() else { return };
        let pretend = self.pretend();
        let work: Vec<(Item, CategoryId, CategoryId)> =
            picked.iter().map(|p| (p.item.clone(), p.shown, self.removal_category(&p.item.path, p.shown))).collect();
        self.basket.clear();
        self.note = None;
        self.result = None;
        self.batch = Some(Batch {
            total: work.len(),
            done: 0,
            current: work.first().map(|(i, ..)| i.path.clone()).unwrap_or_default(),
            unmeasured: self.scan.unmeasured(),
            available: self.scan.space.available,
            outcomes: Vec::new(),
            in_bin: false,
        });
        let tx = self.jobs_tx.clone();
        std::thread::spawn(move || {
            // Read right before acting, so the result is what the drive says changed.
            let before = (!pretend).then(|| drives::free_now(&layout.drive));
            for (item, shown, category) in work {
                let _ = tx.send(Job::BatchNext { path: item.path.clone() });
                let result = if pretend {
                    std::thread::sleep(Duration::from_millis(250));
                    Ok(Landed::Gone)
                } else {
                    remove_now(&item.path, category, &layout)
                };
                let _ = tx.send(Job::BatchItem { item, shown, for_good: browse::deletes_for_good(category), result });
            }
            let space = (!pretend).then(|| drives::disk_space(&layout.drive));
            let free = before.map(|b| FreeChange::since(&layout.drive, b));
            let _ = tx.send(Job::BatchDone { space, free });
        });
    }

    pub(super) fn batch_next(&mut self, path: PathBuf) {
        if let Some(batch) = &mut self.batch {
            batch.current = path;
        }
    }

    pub(super) fn batch_item(&mut self, item: Item, shown: CategoryId, for_good: bool, result: Result<Landed, String>) {
        let dry_run = self.dry_run && !self.demo;
        let picked = Picked { item, shown };
        // Read before the lists forget the caches that went with it.
        let whole = size(self.whole_size(&picked.item));
        let (fate, went, failed) = match result {
            Err(error) => (t!("fate.failed", why = first_line(&error)), "", true),
            Ok(_) if dry_run && for_good => (t!("fate.would_delete").to_string(), "gone", false),
            Ok(_) if dry_run => (t!("fate.would_bin").to_string(), "bin", false),
            Ok(landed) => {
                let (fate, _) = self.account(&picked.item, shown, for_good, landed);
                let (text, went) = match &fate {
                    Fate::Gone => (t!("fate.for_good").to_string(), "gone"),
                    Fate::InBin => (t!("cat.trash").to_string(), "bin"),
                    Fate::Lost => (t!("fate.too_big").to_string(), "gone"),
                    Fate::Unsure => (t!("fate.removed").to_string(), ""),
                    // Emptied but for what the running app holds open: done, not failed.
                    Fate::Partly { freed, left } => (t!("fate.partly", size = size(*freed), left = left), "gone"),
                };
                if let Some(batch) = &mut self.batch {
                    batch.in_bin |= fate == Fate::InBin;
                }
                (text, went, false)
            }
        };
        let target = Target { size: whole, ..self.basket_target(&picked, fate, went, failed) };
        if let Some(batch) = &mut self.batch {
            batch.done += 1;
            batch.outcomes.push(target);
        }
    }

    pub(super) fn batch_done(&mut self, space: Option<Space>, free: Option<FreeChange>) {
        let Some(batch) = self.batch.take() else { return };
        let dry_run = self.dry_run && !self.demo;
        self.take_space(space, batch.unmeasured);
        if let Some(drive) = self.drives.get(self.drive) {
            self.scans.insert(drive.id.clone(), self.scan.clone());
        }
        let now = self.space_now();
        let drive = self.drives.get(self.drive).map(|d| d.name.clone()).unwrap_or_default();
        // What the drive says, or in the demo what the made-up drive says.
        let gained = match free {
            Some(change) => change.gained(),
            None => now.available as i64 - batch.available as i64,
        };
        let failed = batch.outcomes.iter().filter(|t| t.failed).count();
        let title = if dry_run {
            t!("result.dry").to_string()
        } else if gained >= NOISE as i64 {
            t!("result.freed", size = size(gained as u64))
        } else if batch.in_bin {
            t!("result.same_yet").to_string()
        } else {
            t!("result.same").to_string()
        };
        let full = if now.total > 0 {
            t!("result.full", drive = drive, pct = pct(now.used, now.total), free = gb(now.available))
        } else {
            String::new()
        };
        let line = match failed {
            0 => full,
            n => format!("{full} · {}", tn!("result.failed", n)),
        };
        let notice = if self.demo {
            Some(t!("result.demo_notice").to_string())
        } else if dry_run {
            Some(t!("result.dry_notice").to_string())
        } else {
            None
        };
        let id = self.next_result;
        self.next_result += 1;
        self.result = Some(BatchResult { id, title, line, items: batch.outcomes, in_bin: batch.in_bin, notice });
        self.dirty = true;
    }
}
