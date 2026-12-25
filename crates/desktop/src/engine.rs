//! What the window knows and does: the drive on screen, its scan, the folder
//! being looked at, and every action. It mirrors the terminal app. Slow work
//! runs on background threads and `tick` picks up their results, so no call
//! from the window waits on the disk.
//!
//! Paths from the window are not trusted: every path it sends back must be
//! one this side listed on screen, and removing it must pass the same rules
//! as in the terminal app, here and again in the core right before acting.
//! A removal also needs a confirmation token handed out for exactly that item
//! or category. The token stops a stale or repeated answer from acting on
//! something else; it does not prove a person clicked, the window's dialog
//! does the asking.

mod basket;
mod clear;
mod find;
mod list;
mod prefs;
mod remove;
#[cfg(test)]
mod tests;
mod tools;
mod view;

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

use serde::Serialize;
use spacehound_core::apps::Uninstaller;
use spacehound_core::browse::{self, Culprit, ListHandle};
use spacehound_core::categories::{CLEARABLE, CategoryId, PerCategory};
use spacehound_core::classify::Usage;
use spacehound_core::developer::{self, DevFolder, VirtualDisk};
use spacehound_core::drives::{self, Drive, FreeChange, Space};
use spacehound_core::format::{gb, size, tilde};
use spacehound_core::i18n;
use spacehound_core::layout::{self, Env, Layout};
use spacehound_core::paths::{inside, key, name};
use spacehound_core::saved::{self, SavedScan};
use spacehound_core::scan::{self, Item, Phase, RecentScans, ScanHandle, ScanSnapshot};
use spacehound_core::shell::{self, Launch};
use spacehound_core::system_data::SystemFacts;
use spacehound_core::{demo, recycle, t};

use crate::settings::Settings;
use basket::{Batch, BatchResult, Picked};
use clear::what_it_clears;
use find::Find;
use remove::remove_now;

pub use tools::Tool;
pub use view::View;

pub struct Options {
    /// A made-up PC: nothing on this one is read or deleted.
    pub demo: bool,
    /// Removals only pretend, for the whole session: like `--dry-run` in the
    /// terminal app, the window cannot turn it off.
    pub dry_run: bool,
    /// spacehound already runs as administrator, so restarting as one would
    /// read nothing more.
    pub elevated: bool,
}

/// A folder opened inside the detail panel.
#[derive(Clone, Debug)]
struct Level {
    path: PathBuf,
    size: u64,
}

#[derive(Clone, Debug)]
enum CulpritState {
    Pending,
    Done(Culprit),
}

/// Where a removed item ended up.
enum Landed {
    /// Deleted for good. In a dry run or the demo, nothing happened.
    Gone,
    /// In this account's Recycle Bin, at this path.
    InBin(PathBuf),
    /// Moved, but this account's Recycle Bin folder is unknown.
    Unsure,
    /// A cache listed as one item, emptied but for what is in use: `freed`
    /// bytes went, `left` says what stayed ("1 item in use stays").
    Partly { freed: u64, left: String },
}

/// What became of a removed item, once the scan's lists know.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Fate {
    /// Deleted for good, or pretended to be.
    Gone,
    /// In the Recycle Bin, still taking its space.
    InBin,
    /// Meant for the Recycle Bin, but Windows deleted it for good (too big for the bin).
    Lost,
    /// Moved, but where to is unknown.
    Unsure,
    /// Emptied but for what is in use, which stays listed.
    Partly { freed: u64, left: String },
}

enum Job {
    /// `shown` is the list it was picked from, `for_good` how it was removed.
    Removed {
        item: Item,
        shown: CategoryId,
        for_good: bool,
        result: Result<Landed, String>,
        space: Option<Space>,
        free: Option<FreeChange>,
    },
    CleanProgress {
        id: CategoryId,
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
    /// `round` tells these dates from those asked for before folder dates
    /// were last forgotten: such an answer may be a folder's own date.
    Usage {
        round: u64,
        found: Vec<(PathBuf, Usage)>,
    },
    /// `ticket` tells these extras from those asked for before a rescan, or
    /// before a fresh scan took the place of a kept one.
    Extras {
        drive: String,
        ticket: u64,
        extras: Extras,
    },
    /// An uninstaller or a Windows tool was opened, or could not be.
    Launched {
        done: String,
        failed: String,
        result: Result<(), String>,
    },
    /// The basket's next item is being removed.
    BatchNext {
        path: PathBuf,
    },
    BatchItem {
        item: Item,
        shown: CategoryId,
        for_good: bool,
        result: Result<Landed, String>,
    },
    BatchDone {
        space: Option<Space>,
        free: Option<FreeChange>,
    },
}

/// What a drive's scan cannot say alone, read once the scan is done and off
/// the window's thread: what System data is made of, the developer folders
/// still there, and WSL and Docker disks.
#[derive(Clone, Debug, Default)]
struct Extras {
    facts: SystemFacts,
    wins: Vec<DevFolder>,
    disks: Vec<VirtualDisk>,
}

/// Categories being cleared, one after the other.
struct Clearing {
    /// Categories not finished yet, in order.
    left: Vec<CategoryId>,
    /// Path being removed right now.
    current: String,
    /// Category sizes before clearing started.
    before: PerCategory<u64>,
    /// The scan as it was, put back after a dry run.
    original: ScanSnapshot,
    /// Space the drive reported beyond what was measured, after the last category.
    unmeasured: u64,
    /// One sentence per finished category.
    done: Vec<String>,
}

/// The way out of a refusal: the app's uninstaller, or a Windows tool.
#[derive(Clone, Debug)]
enum Fix {
    Uninstall(Uninstaller),
    Open(Tool),
}

/// What a confirmation is for.
#[derive(Clone)]
enum Ask {
    /// `shown` is the list it is in.
    Remove {
        item: Item,
        shown: CategoryId,
    },
    Clear(Vec<CategoryId>),
    /// Everything in the basket, as it was when the confirmation was handed out.
    Basket(Vec<Picked>),
    Uninstall {
        item: Item,
        shown: CategoryId,
        app: Uninstaller,
    },
}

/// A confirmation handed to the window, waiting for the user's answer.
struct Pending {
    token: u64,
    ask: Ask,
    drive: String,
    at: Instant,
}

/// A drive's scan kept from an earlier run, on screen while a fresh one runs.
/// Nothing may be removed meanwhile: what it lists may be gone, or bigger or
/// smaller now, so sizes and what removing frees would be wrong.
struct Refresh {
    kept: SavedScan,
    /// The fresh scan so far, for its progress.
    live: ScanSnapshot,
}

/// What the window shows in its confirmation dialog. Only `token` comes back.
#[derive(Clone, Debug, Serialize)]
pub struct Confirmation {
    pub token: u64,
    pub title: String,
    /// What goes, one per line, so the path is not lost inside a sentence.
    pub targets: Vec<Target>,
    /// What happens to it, said below the targets.
    pub body: String,
    /// In the demo or a dry run, the line that says nothing really goes.
    pub notice: Option<String>,
    pub button: String,
    /// True when the answer deletes for good rather than moving to the Recycle Bin.
    pub for_good: bool,
}

/// One thing a confirmation is about: a path, or a whole category.
#[derive(Clone, Debug, Serialize)]
pub struct Target {
    pub text: String,
    pub size: String,
    /// The text is a path, shown in monospace.
    pub path: bool,
    /// What happens or happened to it, when a list mixes ways:
    /// "Recycle Bin", "deleted for good", "could not remove · in use".
    pub fate: Option<String>,
    /// Where it went, for the window's colours whatever the language: "bin",
    /// "gone" (deleted for good), or "" when neither is known.
    pub went: &'static str,
    /// The fate is bad news.
    pub failed: bool,
}

impl Target {
    fn path(text: String, size: String) -> Target {
        Target { text, size, path: true, fate: None, went: "", failed: false }
    }
}

/// One line about the last action.
#[derive(Clone, Debug, Serialize)]
pub struct Note {
    pub text: String,
    pub error: bool,
}

/// Longest list the detail panel shows.
const MAX_ROWS: usize = 150;
/// Most items whose dates are read to sort a list by last use: the biggest.
/// Smaller ones have no date yet, so they come last, by size.
const DATED_FOR_SORT: usize = 2_000;
/// Sizes below this are not worth suggesting.
const WORTH_CLEARING: u64 = 50_000_000;
/// How long a confirmation stays valid.
const CONFIRM_FOR: Duration = Duration::from_secs(120);
// The ids of two refusals, matched on before they are put in words.
const NOT_LISTED: &str = "refuse.not_listed";
const UNCLEAR: &str = "refuse.unclear";

pub struct Engine {
    demo: bool,
    dry_run: bool,
    /// Dry run was asked for at start, so it stays on.
    dry_run_forced: bool,
    drives: Vec<Drive>,
    /// Space on each drive when the list was read, by drive id.
    spaces: HashMap<String, Space>,
    /// Index of the drive on screen.
    drive: usize,
    layout: Option<Layout>,
    scan: ScanSnapshot,
    /// Finished scans, by drive id.
    scans: RecentScans,
    scan_handle: Option<ScanHandle>,
    scan_version: u64,
    /// When the scan on screen started, for the time it has taken so far.
    scan_started: Instant,
    selected: CategoryId,
    /// The largest files of the drive are listed, instead of a category.
    largest: bool,
    /// Folders opened below the category, outermost first.
    stack: Vec<Level>,
    /// Contents of the innermost opened folder.
    children: Vec<Item>,
    /// True while the opened folder is still being measured.
    listing: bool,
    list_handle: Option<ListHandle>,
    list_version: u64,
    /// The item shown open, with its actions.
    focus: Option<PathBuf>,
    junk_only: bool,
    usage: HashMap<PathBuf, Usage>,
    usage_asked: HashSet<PathBuf>,
    /// Counts how often dates were forgotten: answers to an earlier round are dropped.
    usage_round: u64,
    culprits: HashMap<PathBuf, CulpritState>,
    culprit_queue: VecDeque<Item>,
    culprit_job: Option<(PathBuf, Arc<AtomicBool>)>,
    /// Dates and culprits need asking for.
    dirty: bool,
    /// Item being moved or deleted right now.
    removing: Option<PathBuf>,
    /// The item being removed is deleted for good.
    removing_for_good: bool,
    clearing: Option<Clearing>,
    pending: Option<Pending>,
    next_token: u64,
    note: Option<Note>,
    /// Estimated bytes cleared since the app started.
    freed: u64,
    /// Things picked for removing together, in the order they were picked.
    /// None lies inside another.
    basket: Vec<Picked>,
    /// The basket being removed.
    batch: Option<Batch>,
    /// What the last basket did, until the next one or a rescan.
    result: Option<BatchResult>,
    next_result: u64,
    /// Something went to the Recycle Bin on this drive since it was last
    /// emptied here: the space is not back yet, and the window says so.
    binned: bool,
    /// What the scan cannot say alone, by drive id.
    extras: HashMap<String, Extras>,
    /// The ticket of the extras asked for, by drive id: only those are kept.
    extras_asked: HashMap<String, u64>,
    next_ticket: u64,
    /// What the list on screen is narrowed to, and its order.
    find: Find,
    /// A scan kept from an earlier run, on screen while a fresh one runs.
    refresh: Option<Refresh>,
    /// Drives whose kept scan was looked for: only the first look in a
    /// session shows one. A rescan shows the scan as it goes, as before.
    kept_looked: HashSet<String>,
    settings: Settings,
    /// Where the settings are kept; None keeps them in memory only.
    settings_file: Option<PathBuf>,
    elevated: bool,
    /// Opens uninstallers and Windows tools; tests put a stand-in here.
    launcher: fn(&Launch) -> Result<(), String>,
    jobs_tx: Sender<Job>,
    jobs: Receiver<Job>,
}

impl Engine {
    /// Lists the drives and starts measuring the first one.
    pub fn new(opts: Options) -> Engine {
        let mut engine = Engine::idle(opts);
        engine.rescan_drives();
        engine
    }

    fn idle(opts: Options) -> Engine {
        let (jobs_tx, jobs) = mpsc::channel();
        Engine {
            demo: opts.demo,
            dry_run: opts.dry_run,
            dry_run_forced: opts.dry_run,
            drives: Vec::new(),
            spaces: HashMap::new(),
            drive: 0,
            layout: None,
            scan: ScanSnapshot::default(),
            scans: RecentScans::default(),
            scan_handle: None,
            scan_version: 0,
            scan_started: Instant::now(),
            selected: CategoryId::Apps,
            largest: false,
            stack: Vec::new(),
            children: Vec::new(),
            listing: false,
            list_handle: None,
            list_version: 0,
            focus: None,
            junk_only: false,
            usage: HashMap::new(),
            usage_asked: HashSet::new(),
            usage_round: 0,
            culprits: HashMap::new(),
            culprit_queue: VecDeque::new(),
            culprit_job: None,
            dirty: false,
            removing: None,
            removing_for_good: false,
            clearing: None,
            pending: None,
            next_token: 1,
            note: None,
            freed: 0,
            basket: Vec::new(),
            batch: None,
            result: None,
            next_result: 1,
            binned: false,
            extras: HashMap::new(),
            extras_asked: HashMap::new(),
            next_ticket: 1,
            find: Find::default(),
            refresh: None,
            kept_looked: HashSet::new(),
            settings: Settings::default(),
            settings_file: None,
            elevated: opts.elevated,
            launcher: shell::launch,
            jobs_tx,
            jobs,
        }
    }

    /// True when nothing is deleted for real.
    fn pretend(&self) -> bool {
        self.demo || self.dry_run
    }

    fn busy(&self) -> bool {
        self.removing.is_some() || self.clearing.is_some() || self.batch.is_some()
    }

    fn home(&self) -> PathBuf {
        self.layout.as_ref().map(|l| l.home.clone()).unwrap_or_else(layout::home_dir)
    }

    fn short(&self, path: &Path) -> String {
        tilde(path, &self.home())
    }

    /// The name to show for an item: what a cache listed as one item is
    /// ("CapCut cache", not "Cache"), its original name in the Recycle Bin.
    fn display_name(&self, path: &Path) -> String {
        if let Some(named) = self.layout.as_ref().and_then(|l| l.root_name(path)) {
            return named.to_string();
        }
        if self.shown_in(path) == CategoryId::Trash && self.stack.is_empty() && !self.demo {
            recycle::display_name(path)
        } else {
            name(path)
        }
    }

    fn drive_id(&self) -> String {
        self.drives.get(self.drive).map(|d| d.id.clone()).unwrap_or_default()
    }

    fn say(&mut self, text: impl Into<String>) {
        self.note = Some(Note { text: text.into(), error: false });
    }

    /// Shows a refusal and hands it back to the window as the error.
    fn refuse<T>(&mut self, text: impl Into<String>) -> Result<T, String> {
        let text = text.into();
        self.note = Some(Note { text: text.clone(), error: true });
        Err(text)
    }

    // ---- background work ------------------------------------------------------

    /// Picks up whatever the background threads finished. Called on every poll.
    pub fn tick(&mut self) {
        if let Some(handle) = &self.scan_handle {
            let version = handle.version();
            if version != self.scan_version {
                self.scan_version = version;
                let snap = handle.snapshot();
                let done = snap.phase == Phase::Done;
                match &mut self.refresh {
                    // The kept scan stays on screen until the fresh one is whole.
                    Some(refresh) if !done => refresh.live = snap,
                    _ => {
                        if self.refresh.is_some() {
                            self.drop_kept();
                        }
                        self.scan = snap;
                    }
                }
                if done {
                    self.keep_scan();
                    self.scan_handle = None;
                    // Dates asked for while a kept scan was on screen were
                    // read before the scan measured those folders.
                    self.forget_all_dates();
                    self.ask_extras();
                }
            }
        }

        if let Some(handle) = &self.list_handle {
            let version = handle.version();
            if version != self.list_version {
                self.list_version = version;
                let listing = handle.get();
                self.children = listing.items;
                self.listing = !listing.done;
                if listing.done {
                    self.list_handle = None;
                    self.forget_folder_dates();
                }
                self.dirty = true;
            }
        }

        while let Ok(job) = self.jobs.try_recv() {
            self.finish(job);
        }

        if std::mem::take(&mut self.dirty) {
            self.enrich();
        }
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
            Job::Usage { round, found } => {
                if round == self.usage_round {
                    self.usage.extend(found);
                }
            }
            Job::Removed { item, shown, for_good, result, space, free } => match result {
                Ok(landed) => self.removed(item, shown, for_good, landed, space, free),
                Err(error) => {
                    self.removing = None;
                    let name = self.display_name(&item.path);
                    let short = first_line(&error);
                    let text = if short.is_empty() {
                        t!("note.could_not_remove", name = name)
                    } else {
                        t!("note.could_not_remove_why", name = name, why = short)
                    };
                    self.note = Some(Note { text, error: true });
                }
            },
            Job::CleanProgress { id, path, freed } => self.clean_progress(id, &path, freed),
            Job::CleanDone { id, skipped, left, space } => self.clean_done(id, skipped, left, space),
            Job::Extras { drive, ticket, extras } => {
                if self.extras_asked.get(&drive) == Some(&ticket) {
                    self.extras.insert(drive, extras);
                }
            }
            Job::Launched { done, failed, result } => match result {
                Ok(()) if done.is_empty() => {}
                Ok(()) => self.say(done),
                Err(why) => self.note = Some(Note { text: t!("note.failed_why", failed = failed, why = why), error: true }),
            },
            Job::BatchNext { path } => self.batch_next(path),
            Job::BatchItem { item, shown, for_good, result } => self.batch_item(item, shown, for_good, result),
            Job::BatchDone { space, free } => self.batch_done(space, free),
        }
    }

    /// Reads what the scan cannot say alone, once per finished scan of a drive.
    fn ask_extras(&mut self) {
        let Some(drive) = self.drives.get(self.drive).cloned() else { return };
        if self.scan.phase != Phase::Done || self.extras.contains_key(&drive.id) || self.extras_asked.contains_key(&drive.id) {
            return;
        }
        let ticket = self.next_ticket;
        self.next_ticket += 1;
        self.extras_asked.insert(drive.id.clone(), ticket);
        if self.demo {
            // Made-up paths: checking them on this PC would drop them all.
            let extras = Extras {
                facts: demo::demo_system_facts(&drive),
                wins: self.scan.developer.clone(),
                disks: demo::demo_virtual_disks(&drive),
            };
            self.extras.insert(drive.id, extras);
            return;
        }
        let Some(layout) = self.layout.clone() else { return };
        let scan = self.scan.clone();
        let tx = self.jobs_tx.clone();
        std::thread::spawn(move || {
            let root = key(&layout.drive.root);
            let mut disks = developer::virtual_disks(&Env::current());
            disks.retain(|d| inside(&key(&d.path), &root));
            let extras = Extras { facts: SystemFacts::read(&layout), wins: developer::quick_wins(&scan, &layout), disks };
            let _ = tx.send(Job::Extras { drive: drive.id, ticket, extras });
        });
    }

    /// Forgets the extras of the drive on screen, read from a scan that is
    /// being replaced, so the next finished scan reads them again.
    fn forget_extras(&mut self) {
        let id = self.drive_id();
        self.extras.remove(&id);
        self.extras_asked.remove(&id);
    }

    /// Shows a drive's scan kept from an earlier run while a fresh one runs,
    /// with the culprits found after it.
    fn show_kept(&mut self, kept: SavedScan) {
        self.scan = kept.snapshot();
        for (path, culprit) in &kept.culprits {
            self.culprits.entry(path.clone()).or_insert_with(|| CulpritState::Done(culprit.clone()));
        }
        self.refresh = Some(Refresh { kept, live: ScanSnapshot::default() });
        self.dirty = true;
        self.ask_extras();
    }

    /// The fresh scan is whole, or the drive is left: lets go of the kept
    /// scan, the culprits it came with and the extras read from it. What
    /// was found during the fresh scan was read from the disk, so it stays.
    fn drop_kept(&mut self) {
        let Some(refresh) = self.refresh.take() else { return };
        for (path, culprit) in &refresh.kept.culprits {
            if matches!(self.culprits.get(path), Some(CulpritState::Done(c)) if c == culprit) {
                self.culprits.remove(path);
            }
        }
        // Picked from a list that may be out of date.
        self.basket.clear();
        self.forget_extras();
        self.dirty = true;
    }

    /// True once the scan on screen is the drive as it is now: whole, and not
    /// one kept from an earlier run. Removing waits for it.
    fn fresh(&self) -> bool {
        self.scan.phase == Phase::Done && self.refresh.is_none()
    }

    /// The extras of the drive on screen, once read.
    fn extras(&self) -> Option<&Extras> {
        self.extras.get(&self.drive_id())
    }

    /// Asks for dates and culprits of what is on screen.
    fn enrich(&mut self) {
        if self.scan.phase != Phase::Done && self.stack.is_empty() {
            return;
        }
        // Sorted by last use, the dates of more than the first screenful decide what comes first.
        let wanted = if self.find.sort == find::Sort::Used {
            let mut all = self.found(true);
            all.truncate(DATED_FOR_SORT);
            all
        } else {
            self.entries()
        };
        let missing: Vec<PathBuf> =
            wanted.into_iter().map(|i| i.path).filter(|p| !self.usage.contains_key(p) && !self.usage_asked.contains(p)).collect();
        if !missing.is_empty() {
            self.usage_asked.extend(missing.iter().cloned());
            if self.demo {
                for path in missing {
                    let used = demo::demo_usage(&path);
                    self.usage.insert(path, used);
                }
            } else {
                let tx = self.jobs_tx.clone();
                let round = self.usage_round;
                std::thread::spawn(move || {
                    let _ = tx.send(Job::Usage { round, found: browse::usage(&missing).into_iter().collect() });
                });
            }
        }

        // Culprits: the open item first, then the biggest few folders on screen.
        if self.listing {
            return;
        }
        let entries = self.entries();
        let focus = self.focus_path(&entries);
        let mut wanted: Vec<Item> = entries.iter().filter(|i| Some(&i.path) == focus.as_ref()).cloned().collect();
        wanted.extend(entries.iter().filter(|i| i.dir).take(6).cloned());
        let mut seen = HashSet::new();
        self.culprit_queue =
            wanted.into_iter().filter(|i| i.dir && !self.culprits.contains_key(&i.path) && seen.insert(i.path.clone())).collect();
        self.next_culprit();
    }

    /// Drops the dates that were only a folder's own, asked for before the
    /// folder was measured, so they are asked again now that what is inside
    /// is known: a folder made in 2024 may hold files changed today. Dates
    /// still on their way were asked for before, so they are dropped when
    /// they come and asked for again too.
    fn forget_folder_dates(&mut self) {
        self.usage.retain(|_, u| u.kind.telling());
        self.usage_asked.retain(|p| self.usage.contains_key(p));
        self.usage_round += 1;
        self.dirty = true;
    }

    /// Drops every date, for a drive just measured: what was read before
    /// may have been a folder's own date, or one an earlier scan knew.
    fn forget_all_dates(&mut self) {
        self.usage.clear();
        self.forget_folder_dates();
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
        let demo = self.demo;
        let category = self.selected;
        let depth = self.stack.len() + 1;
        // Added to the drive's kept scan, so the next start shows it at once.
        // Only once the scan on screen is fresh: the one being written now
        // would be overwritten with the old one and this culprit.
        let keep_in = self.layout.as_ref().filter(|l| !demo && l.remembers_scans() && self.fresh()).map(|l| l.drive.clone());
        std::thread::spawn(move || {
            let culprit = if demo {
                std::thread::sleep(Duration::from_millis(350));
                demo::demo_culprit(category, &item.path, item.size, depth)
            } else {
                browse::find_culprit(&item.path, &cancel)
            };
            if !cancel.load(Ordering::Relaxed) {
                if let Some(drive) = keep_in {
                    saved::remember_culprit(&drive, &item.path, &culprit);
                }
                let _ = tx.send(Job::Culprit { path: item.path, culprit });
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
    }

    fn stop_work(&mut self) {
        if let Some(handle) = self.scan_handle.take() {
            handle.cancel();
        }
        self.stop_listing();
        self.pending = None;
        self.drop_culprit_work();
    }

    // ---- drives and scanning ----------------------------------------------------

    /// Lists the drives again and measures the one on screen from scratch.
    pub fn rescan(&mut self) -> Result<(), String> {
        if self.busy() {
            return self.refuse(t!("refuse.wait_removal"));
        }
        self.rescan_drives();
        Ok(())
    }

    fn rescan_drives(&mut self) {
        self.stop_work();
        browse::forget_all_sizes();
        self.scans.clear();
        self.scan = ScanSnapshot::default();
        self.note = None;
        self.reset_view();
        self.culprits.clear();
        self.forget_all_dates();
        self.extras.clear();
        self.extras_asked.clear();
        self.refresh = None;
        self.forget_basket();

        let current = self.drives.get(self.drive).map(|d| d.id.clone());
        self.drives = if self.demo { demo::demo_drives() } else { drives::list_drives() };
        self.spaces =
            self.drives.iter().map(|d| (d.id.clone(), if self.demo { demo::demo_space(d) } else { drives::disk_space(d) })).collect();
        if self.drives.is_empty() {
            self.layout = None;
            self.note = Some(Note { text: t!("note.no_drives").into(), error: true });
            return;
        }
        self.drive = current.and_then(|id| self.drives.iter().position(|d| d.id == id)).unwrap_or(0);
        self.load();
    }

    /// Works out the drive's layout, then shows its last scan or measures it.
    /// The first time a drive is shown, the scan kept from an earlier run is
    /// shown at once while it is measured again.
    fn load(&mut self) {
        let Some(drive) = self.drives.get(self.drive).cloned() else { return };
        // Read before the layout, which takes longer. Never in the demo: its drives have real letters.
        let first_look = self.kept_looked.insert(drive.id.clone());
        let kept = (first_look && !self.demo && !self.scans.contains_key(&drive.id)).then(|| saved::load(&drive)).flatten();
        let layout = if self.demo {
            // What was kept on the made-up PC lasts until it closes.
            demo::demo_layout(&drive).with_kept(self.layout.as_ref().map(|l| l.kept().clone()).unwrap_or_default())
        } else {
            layout::layout_for(&drive)
        };
        if layout.kept().unreadable() {
            self.note = Some(Note { text: t!("refuse.kept_unreadable").into(), error: true });
        }
        let handle = if let Some(cached) = self.scans.get(&drive.id) {
            self.scan = cached.clone();
            self.dirty = true;
            self.layout = Some(layout.clone());
            self.ask_extras();
            None
        } else if self.demo {
            Some(demo::start_demo_scan(&layout))
        } else {
            Some(scan::start_scan(&layout))
        };
        if handle.is_some() {
            self.scan_started = Instant::now();
        }
        self.layout = Some(layout);
        self.scan_version = 0;
        let measuring = handle.is_some();
        self.scan_handle = handle;
        if let Some(kept) = kept.filter(|_| measuring) {
            self.show_kept(kept);
        }
    }

    /// Keeps the scan on screen as this drive's, for going back to it. A
    /// drive whose scan is dropped to make room starts from the scan kept on
    /// disk when shown again.
    fn keep_scan(&mut self) {
        let Some(drive) = self.drives.get(self.drive) else { return };
        if let Some(dropped) = self.scans.insert(drive.id.clone(), self.scan.clone()) {
            self.kept_looked.remove(&dropped);
        }
    }

    fn reset_view(&mut self) {
        self.stack.clear();
        self.children.clear();
        self.listing = false;
        self.focus = None;
        self.find.reset();
    }

    /// Shows another drive, by its id ("D:").
    pub fn open_drive(&mut self, id: &str) -> Result<(), String> {
        let Some(next) = self.drives.iter().position(|d| d.id == id) else {
            return self.refuse(t!("refuse.no_such_drive"));
        };
        if self.busy() {
            return self.refuse(t!("refuse.wait_removal"));
        }
        if next == self.drive {
            return Ok(());
        }
        // Keep what this drive's scan knows, removals included; a kept scan is
        // not this drive as it is now, so the next look measures it again.
        if self.fresh() {
            self.keep_scan();
        }
        self.drop_kept();
        self.stop_work();
        self.drive = next;
        self.scan = ScanSnapshot::default();
        self.note = None;
        self.forget_basket();
        self.binned = false;
        self.reset_view();
        self.load();
        Ok(())
    }

    /// Opens Explorer with a listed item selected.
    pub fn reveal(&mut self, path: &str) -> Result<(), String> {
        let item = self.listed(path)?;
        if self.demo {
            self.say(t!("note.demo_reveal", path = self.short(&item.path)));
            return Ok(());
        }
        match browse::reveal(&item.path) {
            Ok(()) => {
                self.say(t!("note.revealed", name = self.display_name(&item.path)));
                Ok(())
            }
            Err(_) => self.refuse(t!("note.reveal_failed", path = self.short(&item.path))),
        }
    }

    /// Why nothing may start right now, or None.
    fn not_now(&self) -> Option<&'static str> {
        if self.busy() {
            Some(t!("refuse.wait_removal"))
        } else if !self.fresh() {
            Some(t!("refuse.wait_scan"))
        } else {
            None
        }
    }

    fn hand_out(&mut self, ask: Ask) -> u64 {
        let token = self.next_token;
        self.next_token += 1;
        let drive = self.drives.get(self.drive).map(|d| d.id.clone()).unwrap_or_default();
        self.pending = Some(Pending { token, ask, drive, at: Instant::now() });
        token
    }

    /// The line a confirmation adds when nothing will really go.
    fn notice(&self) -> Option<String> {
        let line = if self.demo {
            t!("confirm.demo_notice")
        } else if self.dry_run {
            t!("confirm.dry_notice")
        } else {
            return None;
        };
        Some(line.into())
    }

    /// A button's label, marked when pressing it only pretends:
    /// "Delete for good (dry run)".
    fn marked(&self, label: &str) -> String {
        if self.demo {
            format!("{label} {}", t!("mode.demo_marker"))
        } else if self.dry_run {
            format!("{label} {}", t!("mode.dry_marker"))
        } else {
            label.to_string()
        }
    }

    /// Checks a listed item can be removed and hands out a confirmation for it.
    pub fn ask_remove(&mut self, path: &str) -> Result<Confirmation, String> {
        if let Some(why) = self.not_now() {
            return self.refuse(why);
        }
        let item = self.listed(path)?;
        if let Some(why) = self.blocked(&item) {
            return self.refuse(why);
        }
        let shown = self.shown_in(&item.path);
        let for_good = self.deletes_for_good(&item.path, shown);
        let name = self.display_name(&item.path);
        let target = Target::path(self.short(&item.path), size(self.whole_size(&item)));
        let (title, body, button) = if for_good {
            (t!("confirm.delete_title", name = name), t!("confirm.delete_body"), t!("button.delete_for_good"))
        } else {
            (t!("confirm.bin_title", name = name), t!("confirm.bin_body"), t!("button.to_bin"))
        };
        // A leftover app folder takes its old caches along: say so, as Caches lists them too.
        let body = match self.held_caches(&item) {
            0 => body.to_string(),
            _ => format!("{body} {}", t!("confirm.caches_go_too")),
        };
        let (notice, button) = (self.notice(), self.marked(button));
        let token = self.hand_out(Ask::Remove { item, shown });
        Ok(Confirmation { token, title, targets: vec![target], body, notice, button, for_good })
    }

    /// Hands out a confirmation for uninstalling the app a listed item is.
    pub fn ask_uninstall(&mut self, path: &str) -> Result<Confirmation, String> {
        if self.busy() {
            return self.refuse(t!("refuse.wait_removal"));
        }
        let item = self.listed(path)?;
        let Some(Fix::Uninstall(app)) = self.blocked(&item).and_then(|why| self.fix_for(&item, &why)) else {
            return self.refuse(t!("refuse.no_one_app"));
        };
        let target = Target::path(self.short(&item.path), size(item.size));
        let name = app.name.clone();
        let (body, button) = if let Some(command) = &app.command {
            // Squirrel's uninstaller (Discord, Slack) asks nothing: this dialog is the only question.
            let what = if spacehound_core::apps::removes_at_once(command) {
                t!("confirm.uninstall_at_once", name = name)
            } else {
                t!("confirm.uninstall_asks", name = name)
            };
            (format!("{what} {}", t!("confirm.uninstall_rescan")), t!("button.uninstall"))
        } else {
            (t!("confirm.uninstall_settings", name = name), t!("tool.open_apps"))
        };
        let (notice, button) = (self.notice(), self.marked(button));
        let shown = self.shown_in(&item.path);
        let token = self.hand_out(Ask::Uninstall { item, shown, app });
        Ok(Confirmation {
            token,
            title: t!("confirm.uninstall_title", name = name),
            targets: vec![target],
            body,
            notice,
            button,
            for_good: false,
        })
    }

    /// Opens a Windows tool a card points to. Opening deletes nothing, so a
    /// dry run opens it too; the demo only says what it would open.
    pub fn open_tool(&mut self, tool: Tool) -> Result<(), String> {
        if self.demo {
            self.say(t!("note.would_open", mode = t!("mode.demo"), what = tool.name()));
            return Ok(());
        }
        let launch = tool.launch(&self.drive_id());
        self.launch(launch, String::new(), t!("note.could_not_open", what = tool.name()));
        Ok(())
    }

    /// Opens something on a background thread: Windows may hold the call
    /// while it asks for administrator rights. `done` is said once it opened.
    fn launch(&mut self, what: Launch, done: String, failed: String) {
        let launcher = self.launcher;
        let tx = self.jobs_tx.clone();
        std::thread::spawn(move || {
            let result = launcher(&what);
            let _ = tx.send(Job::Launched { done, failed, result });
        });
    }

    /// Whether spacehound may restart as administrator now. False when there
    /// is nothing to restart (the demo says what it would do).
    pub fn may_restart(&mut self) -> Result<bool, String> {
        if self.busy() {
            return self.refuse(t!("refuse.wait_removal"));
        }
        if self.elevated {
            return self.refuse(t!("refuse.already_admin"));
        }
        if self.demo {
            self.say(t!("note.demo_admin"));
            return Ok(false);
        }
        Ok(true)
    }

    /// Says why restarting as administrator did not happen.
    pub fn restart_failed(&mut self, why: &str) -> String {
        let text = t!("note.still_not_admin", why = why);
        self.note = Some(Note { text: text.clone(), error: true });
        text
    }

    /// Checks the categories can be cleared and hands out a confirmation for them.
    pub fn ask_clear(&mut self, ids: &[CategoryId]) -> Result<Confirmation, String> {
        if let Some(why) = self.not_now() {
            return self.refuse(why);
        }
        if ids.is_empty() {
            return self.refuse(t!("refuse.nothing_to_clear"));
        }
        let mut wanted = Vec::new();
        for id in CLEARABLE {
            if ids.contains(&id) {
                if !self.can_clear(id) {
                    return self.refuse(t!("refuse.cannot_clear_now", name = id.name()));
                }
                wanted.push(id);
            }
        }
        if wanted.len() != ids.len() {
            return self.refuse(t!("refuse.only_clearable"));
        }
        let total: u64 = wanted.iter().map(|id| self.clearable(*id)).sum();
        let targets = wanted
            .iter()
            .map(|id| Target {
                text: capitalize(what_it_clears(*id)),
                size: gb(self.clearable(*id)),
                path: false,
                fate: None,
                went: "",
                failed: false,
            })
            .collect();
        let title = t!("confirm.delete_title", name = gb(total));
        let body = t!("confirm.clear_body");
        let (notice, button) = (self.notice(), self.marked(t!("button.delete_for_good")));
        let token = self.hand_out(Ask::Clear(wanted));
        Ok(Confirmation { token, title, targets, body: body.into(), notice, button, for_good: true })
    }

    /// Carries out a confirmation handed out earlier, after checking everything again.
    pub fn confirm(&mut self, token: u64) -> Result<(), String> {
        let Some(pending) = self.pending.take() else { return self.refuse(t!("refuse.nothing_waiting")) };
        let drive = self.drives.get(self.drive).map(|d| d.id.clone()).unwrap_or_default();
        if pending.token != token || pending.drive != drive || pending.at.elapsed() > CONFIRM_FOR {
            return self.refuse(t!("refuse.out_of_date"));
        }
        // Opening an uninstaller removes nothing itself, so it need not wait for the scan.
        let removal = matches!(pending.ask, Ask::Remove { .. } | Ask::Clear(_) | Ask::Basket(_));
        if let Some(why) = self.not_now().filter(|_| removal) {
            return self.refuse(why);
        }
        match pending.ask {
            Ask::Uninstall { item, shown, app } => self.uninstall(item, shown, app)?,
            Ask::Remove { item, shown } => {
                let still_listed = shown == self.shown_in(&item.path) && self.entries().contains(&item);
                if !still_listed {
                    return self.refuse(i18n::text(NOT_LISTED));
                }
                if let Some(why) = self.blocked(&item) {
                    return self.refuse(why);
                }
                self.start_remove(item, shown);
            }
            Ask::Clear(ids) => {
                if let Some(id) = ids.iter().find(|id| !self.can_clear(**id)) {
                    return self.refuse(t!("refuse.cannot_clear_now", name = id.name()));
                }
                self.start_clear(ids);
            }
            Ask::Basket(picked) => self.confirm_basket(picked)?,
        }
        Ok(())
    }

    /// Opens an app's uninstaller, after checking the item is still that app on screen.
    fn uninstall(&mut self, item: Item, shown: CategoryId, app: Uninstaller) -> Result<(), String> {
        if self.busy() {
            return self.refuse(t!("refuse.wait_removal"));
        }
        let still = shown == self.shown_in(&item.path)
            && self.entries().contains(&item)
            && self.blocked(&item).and_then(|why| self.fix_for(&item, &why)).is_some_and(|f| matches!(f, Fix::Uninstall(a) if a == app));
        if !still {
            return self.refuse(i18n::text(NOT_LISTED));
        }
        let name = app.name;
        let (launch, opens) = match app.command {
            Some(command) => (Launch::Command(command), t!("uninstall.uninstaller_of", name = name)),
            None => (Tool::Apps.launch(&self.drive_id()), Tool::Apps.name().to_string()),
        };
        if self.pretend() {
            let why = if self.demo { t!("mode.demo") } else { t!("mode.dry") };
            self.say(t!("note.would_open_uninstall", mode = why, what = opens));
            return Ok(());
        }
        self.launch(launch, t!("note.opened_rescan", what = opens, name = name), t!("note.could_not_open", what = opens));
        Ok(())
    }
}

/// The first line of an error, kept short enough for one line on screen.
fn first_line(error: &str) -> String {
    error.lines().next().unwrap_or("").chars().take(160).collect()
}

fn capitalize(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map(|c| c.to_uppercase().collect::<String>() + chars.as_str()).unwrap_or_default()
}

/// Reads a category id the window sent ("caches", "trash", ...).
pub fn parse_category(text: &str) -> Result<CategoryId, String> {
    CategoryId::ALL
        .into_iter()
        .find(|id| serde_json::to_value(id).ok().and_then(|v| v.as_str().map(|s| s == text)).unwrap_or(false))
        .ok_or_else(|| t!("refuse.unknown_category", category = text))
}
