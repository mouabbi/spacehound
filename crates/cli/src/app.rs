//! What the interactive view knows and does: the drive on screen, its scan,
//! the folder being looked at, and every action. Slow work runs on background
//! threads; `tick` picks up their results.

mod choices;
mod clear;
mod list;
mod remove;
#[cfg(test)]
mod tests;

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

use spacehound_core::apps::{self, InstalledApps, installed_tag};
use spacehound_core::browse::{self, Culprit, ListHandle};
use spacehound_core::categories::CategoryId;
use spacehound_core::classify::{Usage, UsageKind, program_reason};
use spacehound_core::developer::{self, DevFolder, VirtualDisk};
use spacehound_core::drives::{self, Drive, FreeChange, Space};
use spacehound_core::format::tilde;
use spacehound_core::layout::{self, Env, Layout};
use spacehound_core::paths::{at_or_inside, key, name};
use spacehound_core::saved::{self, SavedScan};
use spacehound_core::scan::{self, Item, Phase, RecentScans, ScanHandle, ScanSnapshot};
use spacehound_core::shell::{self, Launch};
use spacehound_core::system_data::SystemFacts;
use spacehound_core::{demo, recycle, t};

pub use choices::{ItemType, Sort, Tool, Uninstall};

/// Opening what Windows offers goes through `spacehound_core::shell`. This
/// app's tests never start a program, whatever path a test takes.
mod launch {
    use spacehound_core::shell::{self, Launch};

    pub fn start(what: &Launch) -> Result<(), String> {
        if cfg!(test) {
            return Err("tests never start programs".into());
        }
        shell::launch(what)
    }

    pub fn restart_as_admin() -> Result<(), String> {
        if cfg!(test) {
            return Err("tests never start programs".into());
        }
        shell::restart_as_admin()
    }
}

pub struct Options {
    pub demo: bool,
    pub dry_run: bool,
    /// Drive to open first: a number, letter, label or any path on it.
    pub drive: Option<String>,
}

/// Which side of the screen the arrow keys move in.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Pane {
    Sidebar,
    List,
}

/// A folder opened inside the detail pane.
#[derive(Clone, Debug)]
pub struct Level {
    pub path: PathBuf,
    pub size: u64,
}

/// A whole category being cleared.
#[derive(Clone)]
pub struct Action {
    pub id: CategoryId,
    /// Path being removed right now.
    pub current: String,
    /// Size of the category before clearing started.
    before: u64,
    /// The scan as it was, put back after a dry run.
    original: ScanSnapshot,
}

/// What is waiting for a second press.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Confirm {
    Category(CategoryId),
    Item(PathBuf),
    /// Removing everything marked.
    Marked,
    /// Opening the uninstaller of the app in this folder.
    Uninstall(PathBuf),
    /// Taking this off the list of what to always keep.
    Unkeep(PathBuf),
    /// Starting again as administrator.
    Admin,
}

/// An item marked to be removed with others, as it was when marked.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Mark {
    pub item: Item,
    /// The name it was listed under ("CapCut cache", a Recycle Bin item's original name).
    pub name: String,
    /// What it is removed as: a cache is deleted for good wherever it is
    /// listed, anything else goes to the Recycle Bin.
    pub category: CategoryId,
    pub for_good: bool,
}

#[derive(Clone, Debug)]
pub enum CulpritState {
    Pending,
    Done(Culprit),
}

/// Where a removed item ended up.
enum Landed {
    /// Deleted for good. In a dry run or the demo, nothing happened.
    Gone,
    /// In this account's Recycle Bin, at this path.
    InBin(PathBuf),
    /// Moved, but this account's Recycle Bin folder is unknown: it may be
    /// there, or Windows may have deleted it for good.
    Unsure,
    /// A cache listed as one item, emptied but for what is in use: `freed`
    /// bytes went, `left` says what stayed ("1 item in use stays").
    Partly { freed: u64, left: String },
}

/// What a removal did to the lists.
enum Taken {
    /// Gone from the lists, with this many bytes: the item's, and those of
    /// the caches inside it listed on their own.
    Done(u64),
    /// Moved, but Windows deleted it for good.
    Lost(u64),
    /// Moved, and where it went is unknown.
    Unsure(u64),
    /// Emptied but for what is in use, which stays listed.
    Partly { freed: u64, left: String },
}

enum Job {
    Removed {
        item: Item,
        category: CategoryId,
        for_good: bool,
        result: Result<Landed, String>,
        space: Option<Space>,
        change: Option<FreeChange>,
    },
    MarkProgress {
        path: PathBuf,
        done: usize,
    },
    MarkedDone {
        outcomes: Vec<(Mark, Result<Landed, String>)>,
        space: Option<Space>,
        change: Option<FreeChange>,
    },
    Planned {
        id: CategoryId,
        items: Vec<Item>,
    },
    CleanProgress {
        path: PathBuf,
        freed: u64,
    },
    CleanDone {
        id: CategoryId,
        skipped: Vec<&'static str>,
        left: Option<u64>,
        space: Option<Space>,
    },
    Culprit {
        path: PathBuf,
        culprit: Culprit,
    },
    /// What a finished scan leaves to read: System data's parts, the developer quick wins, the virtual disks.
    Extras {
        drive: String,
        facts: SystemFacts,
        wins: Vec<DevFolder>,
        disks: Vec<VirtualDisk>,
    },
}

/// Longest list the detail pane draws.
pub const MAX_ROWS: usize = 150;
/// Why nothing is removed while saved results are on screen.
pub fn refreshing() -> &'static str {
    t!("note.refreshing")
}
/// Sizes below this are not worth suggesting.
const WORTH_CLEARING: u64 = 50_000_000;
const CONFIRM_FOR: Duration = Duration::from_secs(4);

pub struct App {
    pub opts: Options,
    pub drives: Vec<Drive>,
    /// Index of the drive on screen.
    pub drive: usize,
    pub layout: Option<Layout>,
    pub scan: ScanSnapshot,
    pub selected: CategoryId,
    /// The largest files of the drive are listed, instead of a category.
    pub largest: bool,
    /// Category under the mouse in the meter or the list.
    pub hover: Option<CategoryId>,
    pub pane: Pane,
    pub row: usize,
    /// Folders opened below the category, outermost first.
    pub stack: Vec<Level>,
    /// Contents of the innermost opened folder.
    pub children: Vec<Item>,
    /// True while the opened folder is still being measured.
    pub listing: bool,
    pub action: Option<Action>,
    pub confirm: Option<Confirm>,
    /// Item being moved or deleted right now.
    pub removing: Option<PathBuf>,
    /// Estimated bytes cleared since the app started.
    pub freed: u64,
    /// One line about the last action.
    pub note: Option<String>,
    pub usage: HashMap<PathBuf, Usage>,
    /// The programs installed on this PC, which labels go by: their folders
    /// are labelled "installed app". None on the made-up PC.
    pub apps: Arc<InstalledApps>,
    pub culprits: HashMap<PathBuf, CulpritState>,
    pub junk_only: bool,
    /// True while the list of keys is open over the view.
    pub help: bool,
    pub quit: bool,
    /// When the scan on screen started, for the time it has taken so far.
    pub scan_started: Instant,
    /// First line of the detail list on screen.
    pub scroll: usize,
    /// Items marked to be removed together, in the order they were marked.
    pub marks: Vec<Mark>,
    /// While the marked items are removed: how many are done, of how many.
    pub batch: Option<(usize, usize)>,
    /// What System data's parts need beyond the scan; None until read.
    pub system_facts: Option<SystemFacts>,
    /// Project folders that rebuild, biggest first: the developer quick wins.
    pub wins: Vec<DevFolder>,
    /// The WSL and Docker disks on this drive.
    pub disks: Vec<VirtualDisk>,
    /// True when spacehound already runs as administrator.
    pub elevated: bool,
    /// The drive's last finished scan, on screen while a fresh one runs
    /// ("results from 2 hours ago · refreshing"); None once that one is done.
    /// Its items may be gone or have changed size since, so nothing is
    /// removed or cleared until the fresh scan is in.
    pub saved: Option<SavedScan>,
    /// Where the fresh scan is, while the saved one is on screen.
    pub refresh_at: String,
    /// Words the list is filtered by: only names that contain them.
    pub search: String,
    /// True while the search line takes the keys.
    pub searching: bool,
    pub sort: Sort,
    pub item_type: ItemType,

    /// The drive the extras on screen were read for.
    extras_for: Option<String>,
    scans: RecentScans,
    scan_handle: Option<ScanHandle>,
    scan_version: u64,
    list_handle: Option<ListHandle>,
    list_version: u64,
    /// Row to land on once the folder being listed is measured.
    list_highlight: Option<PathBuf>,
    confirm_at: Instant,
    culprit_queue: VecDeque<Item>,
    culprit_job: Option<(PathBuf, Arc<AtomicBool>)>,
    enrich_due: Option<Instant>,
    jobs_tx: Sender<Job>,
    jobs: Receiver<Job>,
    clean_queue: Option<Vec<Item>>,
    first_load: bool,
}

impl App {
    pub fn new(opts: Options) -> App {
        let (jobs_tx, jobs) = mpsc::channel();
        let mut app = App {
            opts,
            drives: Vec::new(),
            drive: 0,
            layout: None,
            scan: ScanSnapshot::default(),
            selected: CategoryId::Apps,
            largest: false,
            hover: None,
            pane: Pane::Sidebar,
            row: 0,
            stack: Vec::new(),
            children: Vec::new(),
            listing: false,
            action: None,
            confirm: None,
            removing: None,
            freed: 0,
            note: None,
            usage: HashMap::new(),
            apps: Arc::default(),
            culprits: HashMap::new(),
            junk_only: false,
            help: false,
            quit: false,
            scan_started: Instant::now(),
            scroll: 0,
            marks: Vec::new(),
            batch: None,
            system_facts: None,
            wins: Vec::new(),
            disks: Vec::new(),
            elevated: shell::is_elevated(),
            saved: None,
            refresh_at: String::new(),
            search: String::new(),
            searching: false,
            sort: Sort::default(),
            item_type: ItemType::default(),
            extras_for: None,
            scans: RecentScans::default(),
            scan_handle: None,
            scan_version: 0,
            list_handle: None,
            list_version: 0,
            list_highlight: None,
            confirm_at: Instant::now(),
            culprit_queue: VecDeque::new(),
            culprit_job: None,
            enrich_due: None,
            jobs_tx,
            jobs,
            clean_queue: None,
            first_load: true,
        };
        app.rescan();
        app
    }

    /// True when nothing is deleted for real.
    pub fn pretend(&self) -> bool {
        self.opts.demo || self.opts.dry_run
    }

    /// Added to what a key would delete when nothing is deleted for real:
    /// the same words as usual, so the dry run shows what a real run does.
    pub fn marker(&self) -> String {
        if self.opts.demo {
            format!(" {}", t!("mode.demo_marker"))
        } else if self.opts.dry_run {
            format!(" {}", t!("mode.dry_marker"))
        } else {
            String::new()
        }
    }

    pub fn home(&self) -> PathBuf {
        self.layout.as_ref().map(|l| l.home.clone()).unwrap_or_else(layout::home_dir)
    }

    pub fn short(&self, path: &Path) -> String {
        tilde(path, &self.home())
    }

    /// The name to show for an item: its original name in the Recycle Bin,
    /// and what a cache listed as one item belongs to ("CapCut cache").
    pub fn display_name(&self, path: &Path) -> String {
        if self.shown_in(path) == CategoryId::Trash && self.stack.is_empty() { recycle::display_name(path) } else { self.folder_name(path) }
    }

    /// A folder's name, or the name of the cache it is ("CapCut cache"):
    /// `Cache` or `GPUCache` alone says nothing about whose it is.
    pub fn folder_name(&self, path: &Path) -> String {
        self.layout.as_ref().and_then(|l| l.root_name(path)).map_or_else(|| name(path), str::to_string)
    }

    /// "Demo" or "Dry run", for what a key would have done.
    fn mode(&self) -> &'static str {
        if self.opts.demo { t!("mode.demo") } else { t!("mode.dry") }
    }

    // ---- background work ------------------------------------------------------

    /// Picks up whatever the background threads finished. Called every frame.
    /// True when anything on screen may have changed, so it is worth drawing again.
    pub fn tick(&mut self) -> bool {
        let mut changed = false;
        if let Some(handle) = &self.scan_handle {
            let version = handle.version();
            if version != self.scan_version {
                changed = true;
                self.scan_version = version;
                let snap = handle.snapshot();
                let done = snap.phase == Phase::Done;
                if !done && self.saved.is_some() {
                    // The saved results stay on screen until these are complete.
                    self.refresh_at = snap.current;
                    self.tick_rest();
                    return true;
                }
                if done && let Some(saved) = self.saved.take() {
                    self.refreshed(&saved);
                }
                self.scan = snap;
                if done {
                    if let Some(drive) = self.drives.get(self.drive) {
                        self.scans.insert(drive.id.clone(), self.scan.clone());
                    }
                    self.scan_handle = None;
                    self.clamp_row();
                    self.ask_extras();
                    self.touch();
                }
            }
        }
        self.tick_rest() || changed
    }

    /// [`App::tick`] past the scan: listings, jobs, timers. True when
    /// anything changed.
    fn tick_rest(&mut self) -> bool {
        let mut changed = false;
        if let Some(handle) = &self.list_handle {
            let version = handle.version();
            if version != self.list_version {
                changed = true;
                self.list_version = version;
                let listing = handle.get();
                self.children = listing.items;
                self.listing = !listing.done;
                if listing.done {
                    if let Some(target) = self.list_highlight.take() {
                        self.row = self.children.iter().position(|c| c.path == target).unwrap_or(0);
                    }
                    self.list_handle = None;
                }
                self.clamp_row();
                self.touch();
            }
        }

        while let Ok(job) = self.jobs.try_recv() {
            changed = true;
            self.finish(job);
        }

        if self.confirm.is_some() && self.confirm_at.elapsed() > CONFIRM_FOR {
            changed = true;
            self.confirm = None;
        }
        if self.enrich_due.is_some_and(|due| Instant::now() >= due) {
            changed = true;
            self.enrich_due = None;
            self.enrich();
        }
        changed
    }

    /// True while something on screen moves by itself: the scan's progress,
    /// a clearing or removal, a listing or a culprit search filling in, a
    /// confirmation counting down, dates about to be read. The screen is
    /// then drawn many times a second; otherwise only when something happens.
    pub fn lively(&self) -> bool {
        self.scan.phase == Phase::Scanning
            || self.scan_handle.is_some()
            || self.action.is_some()
            || self.removing.is_some()
            || self.listing
            || self.culprit_job.is_some()
            || self.confirm.is_some()
            || self.enrich_due.is_some()
    }

    fn finish(&mut self, job: Job) {
        match job {
            Job::Culprit { path, culprit } => {
                if self.culprit_job.as_ref().is_some_and(|(p, _)| *p == path) {
                    self.culprit_job = None;
                    self.culprits.insert(path, CulpritState::Done(culprit));
                    self.next_culprit();
                }
            }
            Job::Removed { item, category, for_good, result, space, change } => match result {
                Ok(landed) => self.removed(item, category, for_good, landed, space, change),
                Err(error) => {
                    self.removing = None;
                    let short = first_line(&error);
                    let name = self.display_name(&item.path);
                    self.note = Some(if short.is_empty() {
                        t!("note.could_not_remove", name = name)
                    } else {
                        t!("note.could_not_remove_why", name = name, why = short)
                    });
                }
            },
            Job::MarkProgress { path, done } => {
                if let Some((_, total)) = self.batch {
                    self.batch = Some((done, total));
                    self.removing = Some(path);
                }
            }
            Job::MarkedDone { outcomes, space, change } => self.marked_done(outcomes, space, change),
            Job::Planned { id, items } => self.clean_queue_ready(id, items),
            Job::CleanProgress { path, freed } => self.clean_progress(&path, freed),
            Job::CleanDone { id, skipped, left, space } => self.clean_done(id, skipped, left, space),
            Job::Extras { drive, facts, wins, disks } => {
                if self.extras_for.as_ref() == Some(&drive) {
                    self.set_extras(facts, wins, disks);
                }
            }
        }
    }

    /// Reads what a finished scan leaves to read, once per drive: what System
    /// data is made of, which project folders rebuild, the WSL and Docker
    /// disks. It reads the drive, so it runs on its own thread.
    fn ask_extras(&mut self) {
        let (Some(layout), Some(drive)) = (self.layout.clone(), self.drives.get(self.drive).cloned()) else { return };
        if self.scan.phase != Phase::Done || self.extras_for.as_ref() == Some(&drive.id) {
            return;
        }
        self.extras_for = Some(drive.id.clone());
        if self.opts.demo {
            // Made-up paths: quick_wins would find none of them on disk.
            let mut wins = self.scan.developer.clone();
            wins.sort_by_key(|w| std::cmp::Reverse(w.size));
            return self.set_extras(demo::demo_system_facts(&drive), wins, demo::demo_virtual_disks(&drive));
        }
        let scan = self.scan.clone();
        let tx = self.jobs_tx.clone();
        std::thread::spawn(move || {
            let facts = SystemFacts::read(&layout);
            let wins = developer::quick_wins(&scan, &layout);
            let root = key(&layout.drive.root);
            let disks = developer::virtual_disks(&Env::current()).into_iter().filter(|d| at_or_inside(&key(&d.path), &root)).collect();
            let _ = tx.send(Job::Extras { drive: drive.id, facts, wins, disks });
        });
    }

    fn set_extras(&mut self, facts: SystemFacts, wins: Vec<DevFolder>, disks: Vec<VirtualDisk>) {
        // The scan dated each one by the newest change inside it.
        for win in &wins {
            if let Some(at) = win.newest {
                self.usage.insert(win.path.clone(), Usage { at, kind: UsageKind::Changed });
            }
        }
        self.system_facts = Some(facts);
        self.wins = wins;
        self.disks = disks;
        self.clamp_row();
        self.touch();
    }

    fn forget_extras(&mut self) {
        self.extras_for = None;
        self.system_facts = None;
        self.wins.clear();
        self.disks.clear();
    }

    /// Asks for dates and culprits once things on screen settle.
    fn touch(&mut self) {
        if self.enrich_due.is_none() {
            self.enrich_due = Some(Instant::now() + Duration::from_millis(120));
        }
    }

    fn enrich(&mut self) {
        if self.scan.phase != Phase::Done && self.stack.is_empty() {
            return;
        }
        // A folder dated by its own time only is asked again: once it is
        // measured, the newest change inside it is known.
        let known = |p: &PathBuf| self.usage.get(p).is_some_and(|u| u.kind.telling());
        let missing: Vec<PathBuf> = self.all_entries().into_iter().take(MAX_ROWS).map(|i| i.path).filter(|p| !known(p)).collect();
        if !missing.is_empty() {
            if self.opts.demo {
                for path in missing {
                    let used = demo::demo_usage(&path);
                    self.usage.insert(path, used);
                }
            } else {
                self.usage.extend(browse::usage(&missing));
            }
        }

        // Culprits: the highlighted folder first, then the biggest few on screen.
        if self.listing {
            return;
        }
        let entries = self.entries();
        let mut wanted: Vec<Item> = entries.get(self.row).cloned().into_iter().collect();
        wanted.extend(entries.iter().filter(|i| i.dir).take(4).cloned());
        let mut seen = std::collections::HashSet::new();
        self.culprit_queue =
            wanted.into_iter().filter(|i| i.dir && !self.culprits.contains_key(&i.path) && seen.insert(i.path.clone())).collect();
        self.next_culprit();
    }

    fn next_culprit(&mut self) {
        if self.culprit_job.is_some() {
            return;
        }
        let Some(item) = self.culprit_queue.pop_front() else { return };
        if self.culprits.contains_key(&item.path) {
            return self.next_culprit();
        }
        self.culprits.insert(item.path.clone(), CulpritState::Pending);
        let cancel = Arc::new(AtomicBool::new(false));
        self.culprit_job = Some((item.path.clone(), cancel.clone()));
        let tx = self.jobs_tx.clone();
        let demo = self.opts.demo;
        let category = self.selected;
        let depth = self.stack.len() + 1;
        // Kept with the drive's saved scan, so the next start shows it at
        // once. Not while a scan runs: the scan it ends with is saved
        // without culprits, in place of the one this would be added to.
        let remember = self.layout.as_ref().filter(|l| !demo && l.remembers_scans() && self.scan_handle.is_none()).map(|l| l.drive.clone());
        std::thread::spawn(move || {
            let culprit = if demo {
                std::thread::sleep(Duration::from_millis(350));
                demo::demo_culprit(category, &item.path, item.size, depth)
            } else {
                browse::find_culprit(&item.path, &cancel)
            };
            if !cancel.load(Ordering::Relaxed) {
                let _ = tx.send(Job::Culprit { path: item.path.clone(), culprit: culprit.clone() });
                if let Some(drive) = remember {
                    saved::remember_culprit(&drive, &item.path, &culprit);
                }
            }
        });
    }

    /// Stops measuring culprits that are no longer on screen.
    fn drop_culprit_work(&mut self) {
        self.culprit_queue.clear();
        if let Some((_, cancel)) = self.culprit_job.take() {
            cancel.store(true, Ordering::Relaxed);
            self.culprits.retain(|_, state| !matches!(state, CulpritState::Pending));
        }
    }

    fn stop_listing(&mut self) {
        if let Some(handle) = self.list_handle.take() {
            handle.cancel();
        }
        self.list_highlight = None;
    }

    fn stop_work(&mut self) {
        if let Some(handle) = self.scan_handle.take() {
            handle.cancel();
        }
        // Shown only while its fresh scan runs.
        self.saved = None;
        self.refresh_at.clear();
        self.stop_listing();
        self.confirm = None;
        self.drop_culprit_work();
    }

    // ---- drives and scanning ----------------------------------------------------

    /// Lists the drives again and measures the one on screen from scratch.
    pub fn rescan(&mut self) {
        if self.action.is_some() || self.removing.is_some() {
            return;
        }
        self.stop_work();
        browse::forget_all_sizes();
        self.scans.clear();
        self.scan = ScanSnapshot::default();
        self.note = None;
        self.reset_view();
        self.culprits.clear();
        // Marked on the old scan; it may be gone or different now.
        self.marks.clear();
        self.forget_extras();

        let current = self.drives.get(self.drive).map(|d| d.id.clone());
        self.drives = if self.opts.demo { demo::demo_drives() } else { drives::list_drives() };
        if self.drives.is_empty() {
            self.note = Some(t!("note.no_drives").into());
            return;
        }
        let keep = current.and_then(|id| self.drives.iter().position(|d| d.id == id));
        self.drive = match keep {
            Some(index) => index,
            None if self.first_load => {
                let asked = drives::pick_drive(self.opts.drive.as_deref(), &self.drives).map(|d| d.id.clone());
                if asked.is_none()
                    && let Some(wanted) = &self.opts.drive
                {
                    self.note = Some(t!("note.no_drive_matches", drive = wanted));
                }
                asked.and_then(|id| self.drives.iter().position(|d| d.id == id)).unwrap_or(0)
            }
            None => 0,
        };
        // At the start, the scan kept from last time shows at once. Asked
        // for a rescan, the user wants it measured now, not an older picture.
        let use_saved = self.first_load;
        self.first_load = false;
        self.load(use_saved);
    }

    /// Works out the drive's layout, then shows its last scan or measures
    /// it. With `use_saved`, the scan kept from an earlier run shows while
    /// the drive is measured afresh.
    fn load(&mut self, use_saved: bool) {
        let Some(drive) = self.drives.get(self.drive).cloned() else { return };
        // Real drives only: the demo's drives have real letters. Read before
        // the layout, which takes longer.
        let saved = if use_saved && !self.opts.demo && !self.scans.contains_key(&drive.id) { saved::load(&drive) } else { None };
        let layout = if self.opts.demo {
            // What was kept on the made-up PC lasts until it closes.
            demo::demo_layout(&drive).with_kept(self.layout.as_ref().map(|l| l.kept().clone()).unwrap_or_default())
        } else {
            layout::layout_for(&drive)
        };
        if layout.kept().unreadable() {
            self.note = Some(t!("refuse.kept_unreadable").into());
        }
        // Read again by layout_for, so an app installed since is seen. The
        // made-up PC's own apps (Discord), so labels and refusals there say
        // what the desktop app says.
        self.apps = apps::installed();
        let handle = if let Some(cached) = self.scans.get(&drive.id) {
            self.scan = cached.clone();
            self.touch();
            None
        } else if self.opts.demo {
            Some(demo::start_demo_scan(&layout))
        } else {
            Some(scan::start_scan(&layout))
        };
        if let Some(saved) = saved {
            self.show_saved(saved);
        }
        if handle.is_some() {
            self.scan_started = Instant::now();
        }
        self.layout = Some(layout);
        self.scan_version = 0;
        self.scan_handle = handle;
        self.ask_extras();
    }

    /// Puts a scan kept from an earlier run on screen while the fresh scan
    /// runs, with the culprits found after it.
    pub fn show_saved(&mut self, saved: SavedScan) {
        self.scan = saved.snapshot();
        for (path, culprit) in &saved.culprits {
            self.culprits.insert(path.clone(), CulpritState::Done(culprit.clone()));
        }
        self.refresh_at.clear();
        self.saved = Some(saved);
        self.touch();
    }

    /// The fresh scan is in, in place of the saved one: what was worked out
    /// from the saved one is worked out again. Culprits found while it ran
    /// stay; those read from the file are found again if still on screen.
    fn refreshed(&mut self, saved: &SavedScan) {
        for (path, culprit) in &saved.culprits {
            if matches!(self.culprits.get(path), Some(CulpritState::Done(shown)) if shown == culprit) {
                self.culprits.remove(path);
            }
        }
        self.refresh_at.clear();
        self.extras_for = None;
        // No longer true.
        if self.note.as_deref() == Some(refreshing()) {
            self.note = None;
        }
    }

    /// True once the scan on screen is complete and fresh: removing and
    /// clearing go by its sizes.
    pub fn settled(&self) -> bool {
        self.scan.phase == Phase::Done && self.saved.is_none()
    }

    fn reset_view(&mut self) {
        self.stack.clear();
        self.children.clear();
        self.listing = false;
        self.row = 0;
        self.scroll = 0;
        self.forget_search();
    }

    /// Shows another drive, by index.
    pub fn set_drive(&mut self, index: usize) {
        if self.action.is_some() || self.removing.is_some() || self.drives.len() < 2 {
            return;
        }
        let next = index % self.drives.len();
        if next == self.drive {
            return;
        }
        // Keep what this drive's scan knows, removals included; not the
        // saved results of an unfinished refresh, which would never be refreshed.
        if self.settled() {
            self.scans.insert(self.drives[self.drive].id.clone(), self.scan.clone());
        }
        self.stop_work();
        self.drive = next;
        self.scan = ScanSnapshot::default();
        self.note = None;
        self.marks.clear();
        self.forget_extras();
        self.reset_view();
        self.pane = Pane::Sidebar;
        self.load(true);
    }

    pub fn next_drive(&mut self, step: isize) {
        let count = self.drives.len() as isize;
        if count > 0 {
            self.set_drive(((self.drive as isize + step).rem_euclid(count)) as usize);
        }
    }

    // ---- moving around ------------------------------------------------------------

    pub fn set_hover(&mut self, hover: Option<CategoryId>) {
        self.hover = hover;
    }

    /// Shows a category in the detail pane, at its top level.
    pub fn select(&mut self, id: CategoryId, pane: Pane) {
        if id == self.selected && self.stack.is_empty() && !self.largest {
            self.set_pane(pane);
            return;
        }
        self.stop_listing();
        self.drop_culprit_work();
        self.confirm = None;
        self.selected = id;
        self.largest = false;
        self.reset_view();
        self.pane = pane;
        self.touch();
    }

    /// Lists the largest files of the whole drive, or goes back to the category.
    pub fn toggle_largest(&mut self) {
        if self.action.is_some() {
            return;
        }
        self.stop_listing();
        self.drop_culprit_work();
        self.confirm = None;
        self.largest = !self.largest;
        self.reset_view();
        self.pane = Pane::List;
        self.touch();
    }

    pub fn move_category(&mut self, delta: isize) {
        let index = self.selected.index() as isize;
        let next = (index + delta).clamp(0, CategoryId::ALL.len() as isize - 1) as usize;
        self.select(CategoryId::ALL[next], Pane::Sidebar);
    }

    pub fn set_pane(&mut self, pane: Pane) {
        if pane == Pane::List && self.row_count() == 0 {
            return;
        }
        self.pane = pane;
    }

    pub fn reveal(&mut self) {
        let path = if self.system_view() {
            self.system_parts().get(self.row).and_then(|p| p.path.clone())
        } else {
            self.entries().get(self.row).map(|i| i.path.clone())
        };
        let Some(path) = path else { return };
        if self.opts.demo {
            self.note = Some(t!("note.demo_reveal", path = self.short(&path)));
            return;
        }
        self.note = Some(match browse::reveal(&path) {
            Ok(()) => t!("note.revealed", name = self.display_name(&path)),
            Err(_) => t!("note.reveal_failed", path = self.short(&path)),
        });
    }

    /// How the highlighted item is uninstalled, when it is an installed app:
    /// with its own uninstaller when Windows lists one for its folder, else
    /// from Settings › Apps.
    pub fn uninstall_for(&self, item: &Item) -> Option<Uninstall> {
        if !item.dir || self.in_system() {
            return None;
        }
        let shown = self.display_name(&item.path);
        let found = self.layout.as_ref().map(|l| l.uninstallers_in(&item.path)).unwrap_or_default();
        match found.as_slice() {
            [one] => {
                let name = one.name.clone();
                return Some(match one.command.clone().filter(|c| !c.trim().is_empty()) {
                    Some(command) => Uninstall::Own { name, command },
                    None => Uninstall::Settings { name },
                });
            }
            [_, ..] => return Some(Uninstall::Settings { name: shown }),
            [] => {}
        }
        // An installed program by where it is (Program Files, the demo's
        // apps): its own folder, not one inside it.
        let label = self.label(item);
        let installed = label.tag() == installed_tag() || label.reason == program_reason();
        (installed && self.stack.is_empty()).then_some(Uninstall::Settings { name: shown })
    }

    /// First press arms, a second press within a few seconds opens the
    /// app's uninstaller, or Settings › Apps. spacehound removes nothing
    /// itself; some uninstallers ask again, others remove the app at once,
    /// so the armed line says which.
    pub fn uninstall(&mut self) {
        if self.action.is_some() || self.removing.is_some() {
            return;
        }
        let Some(item) = self.entries().get(self.row).cloned() else { return };
        let Some(how) = self.uninstall_for(&item) else { return };
        if self.confirm != Some(Confirm::Uninstall(item.path.clone())) {
            self.arm(Confirm::Uninstall(item.path));
            return;
        }
        self.confirm = None;
        let what = match &how {
            Uninstall::Own { name, .. } => t!("uninstall.uninstaller_of", name = name),
            Uninstall::Settings { .. } => t!("uninstall.settings").into(),
        };
        if self.pretend() {
            self.note = Some(t!("note.would_open", mode = self.mode(), what = what));
            return;
        }
        let result = match &how {
            Uninstall::Own { command, .. } => launch::start(&Launch::Command(command.clone())),
            Uninstall::Settings { .. } => launch::start(&Launch::Page(shell::APPS_SETTINGS)),
        };
        self.note = Some(match (result, how) {
            (Ok(()), Uninstall::Own { name, .. }) => t!("note.opened_uninstaller", name = name),
            (Ok(()), Uninstall::Settings { name }) => t!("note.opened_settings", name = name),
            (Err(error), _) => t!("note.open_failed", what = what, error = error),
        });
    }

    /// The Windows tools that shrink the highlighted part of System data.
    pub fn tools(&self) -> Vec<Tool> {
        self.system_parts().get(self.row).map(Tool::for_part).unwrap_or_default()
    }

    /// Opens Storage Sense or Disk Cleanup, when the highlighted part of
    /// System data names it. Opening deletes nothing, so one press is
    /// enough and a dry run opens it too; the demo only says what it would
    /// open. The words are the desktop app's.
    pub fn open_tool(&mut self, tool: Tool) {
        if !self.tools().contains(&tool) {
            return;
        }
        if self.opts.demo {
            self.note = Some(t!("note.would_open", mode = t!("mode.demo"), what = tool.name()));
            return;
        }
        let result = match tool {
            Tool::StorageSense => launch::start(&Launch::Page(shell::STORAGE_SENSE)),
            Tool::DiskCleanup => {
                let letter = self.drives.get(self.drive).map(|d| d.letter).unwrap_or('C');
                launch::start(&Launch::disk_cleanup(&letter.to_string()))
            }
        };
        self.note = Some(match result {
            Ok(()) => t!("note.opened", what = tool.name()),
            Err(error) => t!("note.open_failed", what = tool.name(), error = error),
        });
    }

    /// True when some folders could not be read and running as
    /// administrator would read them.
    pub fn can_elevate(&self) -> bool {
        !self.elevated && self.scan.phase == Phase::Done && !self.scan.blocked.is_empty()
    }

    /// First press arms, a second press starts spacehound again as
    /// administrator, with the same options, and closes this one.
    pub fn run_as_admin(&mut self) {
        if !self.can_elevate() || self.action.is_some() || self.removing.is_some() {
            return;
        }
        if self.confirm != Some(Confirm::Admin) {
            self.arm(Confirm::Admin);
            return;
        }
        self.confirm = None;
        if self.opts.demo {
            self.note = Some(t!("note.demo_admin").into());
            return;
        }
        match launch::restart_as_admin() {
            Ok(()) => self.quit = true,
            Err(error) => self.note = Some(t!("note.admin_failed", error = error)),
        }
    }

    fn arm(&mut self, confirm: Confirm) {
        self.confirm = Some(confirm);
        self.confirm_at = Instant::now();
    }

    /// Stops background work before quitting.
    pub fn stop(&mut self) {
        self.stop_work();
    }
}

/// "Read-only drive" from "read-only drive".
fn capitalize(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map(|c| c.to_uppercase().collect::<String>() + chars.as_str()).unwrap_or_default()
}

fn paths_name(path: &Path) -> String {
    name(path)
}

/// The first line of an error, at most 120 characters.
fn first_line(error: &str) -> String {
    error.lines().next().unwrap_or("").chars().take(120).collect()
}

#[cfg(test)]
mod list_tests {
    use super::*;
    use spacehound_core::classify::now_ms;

    #[test]
    fn item_types_go_by_extension() {
        let file = |path: &str| Item { path: PathBuf::from(path), size: 1, dir: false };
        let folder = |path: &str| Item { path: PathBuf::from(path), size: 1, dir: true };
        let cases = [
            (file(r"C:\v\Final.MP4"), ItemType::Videos),
            (file(r"C:\v\clip.mkv"), ItemType::Videos),
            (file(r"C:\d\Archive.zip"), ItemType::Archives),
            (file(r"C:\d\logs.tar.gz"), ItemType::Archives),
            (file(r"C:\d\node-v22.msi"), ItemType::Installers),
            (file(r"C:\d\VSCodeUserSetup-x64.exe"), ItemType::Installers),
            (file(r"C:\d\Win11_24H2.iso"), ItemType::DiskImages),
            (file(r"C:\wsl\ext4.vhdx"), ItemType::DiskImages),
            (folder(r"C:\d\renders.mp4"), ItemType::Folders),
        ];
        for (item, wanted) in &cases {
            for kind in [ItemType::Videos, ItemType::Archives, ItemType::Installers, ItemType::DiskImages, ItemType::Folders] {
                assert_eq!(kind.matches(item), kind == *wanted, "{:?} as {kind:?}", item.path);
            }
            assert!(ItemType::All.matches(item));
        }
        // A program that is not an installer, a file with no extension.
        assert!(!ItemType::Installers.matches(&file(r"C:\d\game.exe")));
        assert!(!ItemType::Archives.matches(&file(r"C:\d\zip")));
    }

    #[test]
    fn sort_and_type_go_round() {
        let mut sort = Sort::default();
        let mut seen = Vec::new();
        for _ in 0..3 {
            seen.push(sort.words());
            sort = sort.next();
        }
        assert_eq!((seen, sort), (vec!["by size", "by last used", "by name"], Sort::Size));
        let mut kind = ItemType::default();
        let mut seen = Vec::new();
        for _ in 0..6 {
            seen.push(kind.words());
            kind = kind.next();
        }
        assert_eq!(seen, ["all", "videos", "archives", "installers", "disk images", "folders"]);
        assert_eq!(kind, ItemType::All);
    }

    #[test]
    fn saved_results_are_never_kept_as_the_drives_scan() {
        let mut done = App::new(Options { demo: true, dry_run: false, drive: None });
        let start = Instant::now();
        while done.scan.phase != Phase::Done && start.elapsed() < Duration::from_secs(10) {
            done.tick();
            std::thread::sleep(Duration::from_millis(20));
        }
        let saved = SavedScan::new(&done.scan, 'C', now_ms());
        let mut app = App::new(Options { demo: true, dry_run: false, drive: None });
        app.show_saved(saved);
        assert!(!app.settled() && app.scan.phase == Phase::Done);
        // Away and back before the refresh is in: measured again, not the saved results as if fresh.
        app.set_drive(1);
        assert!(app.saved.is_none());
        app.set_drive(0);
        assert!(app.saved.is_none() && app.scan.phase != Phase::Done);
    }
}

#[cfg(test)]
mod open_folder_tests {
    use super::*;

    #[test]
    fn removing_the_open_folder_goes_back_to_the_category() {
        let mut app = App::new(Options { demo: true, dry_run: false, drive: None });
        let start = Instant::now();
        while app.scan.phase != Phase::Done && start.elapsed() < Duration::from_secs(10) {
            app.tick();
            std::thread::sleep(Duration::from_millis(20));
        }
        app.select(CategoryId::Documents, Pane::List);
        app.row = app.entries().iter().position(|i| name(&i.path) == "thesis").unwrap();
        app.toggle_mark();
        app.open();
        assert_eq!(app.stack.len(), 1);
        app.remove_marked();
        app.remove_marked();
        let start = Instant::now();
        while app.batch.is_some() && start.elapsed() < Duration::from_secs(5) {
            app.tick();
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(app.stack.is_empty() && app.children.is_empty());
        assert!(app.entries().iter().all(|i| name(&i.path) != "thesis"));
    }
}
