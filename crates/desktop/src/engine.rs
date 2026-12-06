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
use spacehound_core::classify::{Label, Usage, Verdict, classify, now_ms};
use spacehound_core::developer::{self, DevFolder, VirtualDisk};
use spacehound_core::drives::{self, Drive, FreeChange, Space};
use spacehound_core::format::{gb, size, tilde};
use spacehound_core::layout::{self, Env, Layout};
use spacehound_core::paths::{at_or_inside, inside, key, name};
use spacehound_core::scan::{self, Item, Phase, ScanHandle, ScanSnapshot};
use spacehound_core::system_data::SystemFacts;
use spacehound_core::{clean, demo, recycle};

use crate::shell::{self, Launch};
use basket::{Batch, BatchResult, Picked};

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
    Usage(Vec<(PathBuf, Usage)>),
    /// `generation` tells extras read before a rescan from those read after.
    Extras {
        drive: String,
        generation: u64,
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

/// The Windows tools a System data card or a refusal can open.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Tool {
    StorageSense,
    DiskCleanup,
    /// Settings › Apps, to uninstall what spacehound has no uninstaller for.
    Apps,
}

impl Tool {
    /// The button's words.
    pub fn label(self) -> &'static str {
        match self {
            Tool::StorageSense => "Open Storage Sense",
            Tool::DiskCleanup => "Open Disk Cleanup",
            Tool::Apps => "Open Settings › Apps",
        }
    }

    fn name(self) -> &'static str {
        match self {
            Tool::StorageSense => "Storage Sense",
            Tool::DiskCleanup => "Disk Cleanup",
            Tool::Apps => "Settings › Apps",
        }
    }

    /// What opening it does.
    fn launch(self, drive: &str) -> Launch {
        match self {
            Tool::StorageSense => Launch::Page("ms-settings:storagesense"),
            Tool::DiskCleanup => Launch::Program("cleanmgr.exe", format!("/d {}", drive.trim_end_matches(':'))),
            Tool::Apps => Launch::Page("ms-settings:appsfeatures"),
        }
    }

    /// Reads a tool id the window sent ("storage_sense").
    pub fn parse(text: &str) -> Result<Tool, String> {
        [Tool::StorageSense, Tool::DiskCleanup, Tool::Apps]
            .into_iter()
            .find(|t| serde_json::to_value(t).ok().and_then(|v| v.as_str().map(|s| s == text)).unwrap_or(false))
            .ok_or_else(|| format!("Unknown tool {text}."))
    }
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
    /// The fate is bad news.
    pub failed: bool,
}

impl Target {
    fn path(text: String, size: String) -> Target {
        Target { text, size, path: true, fate: None, failed: false }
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
/// Sizes below this are not worth suggesting.
const WORTH_CLEARING: u64 = 50_000_000;
/// How long a confirmation stays valid.
const CONFIRM_FOR: Duration = Duration::from_secs(120);
const NOT_LISTED: &str = "That item is not in the list on screen any more.";
const UNCLEAR: &str = "Two items on screen have names spacehound cannot tell apart. Use File Explorer for these.";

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
    scans: HashMap<String, ScanSnapshot>,
    scan_handle: Option<ScanHandle>,
    scan_version: u64,
    /// When the scan on screen started, for the time it has taken so far.
    scan_started: Instant,
    selected: CategoryId,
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
    extras_asked: HashSet<String>,
    /// Counts rescans, so extras read before one are not kept after it.
    extras_generation: u64,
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
            scans: HashMap::new(),
            scan_handle: None,
            scan_version: 0,
            scan_started: Instant::now(),
            selected: CategoryId::Apps,
            stack: Vec::new(),
            children: Vec::new(),
            listing: false,
            list_handle: None,
            list_version: 0,
            focus: None,
            junk_only: false,
            usage: HashMap::new(),
            usage_asked: HashSet::new(),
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
            extras_asked: HashSet::new(),
            extras_generation: 0,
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
        if self.selected == CategoryId::Trash && self.stack.is_empty() && !self.demo { recycle::display_name(path) } else { name(path) }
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
                self.scan = snap;
                if done {
                    if let Some(drive) = self.drives.get(self.drive) {
                        self.scans.insert(drive.id.clone(), self.scan.clone());
                    }
                    self.scan_handle = None;
                    self.dirty = true;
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
            Job::Usage(found) => self.usage.extend(found),
            Job::Removed { item, shown, for_good, result, space, free } => match result {
                Ok(landed) => self.removed(item, shown, for_good, landed, space, free),
                Err(error) => {
                    self.removing = None;
                    let name = self.display_name(&item.path);
                    let short = first_line(&error);
                    let text =
                        if short.is_empty() { format!("Could not remove {name}.") } else { format!("Could not remove {name}: {short}") };
                    self.note = Some(Note { text, error: true });
                }
            },
            Job::CleanProgress { id, path, freed } => self.clean_progress(id, &path, freed),
            Job::CleanDone { id, skipped, left, space } => self.clean_done(id, skipped, left, space),
            Job::Extras { drive, generation, extras } => {
                if generation == self.extras_generation {
                    self.extras.insert(drive, extras);
                }
            }
            Job::Launched { done, failed, result } => match result {
                Ok(()) if done.is_empty() => {}
                Ok(()) => self.say(done),
                Err(why) => self.note = Some(Note { text: format!("{failed}: {why}."), error: true }),
            },
            Job::BatchNext { path } => self.batch_next(path),
            Job::BatchItem { item, shown, for_good, result } => self.batch_item(item, shown, for_good, result),
            Job::BatchDone { space, free } => self.batch_done(space, free),
        }
    }

    /// Reads what the scan cannot say alone, once per finished scan of a drive.
    fn ask_extras(&mut self) {
        let Some(drive) = self.drives.get(self.drive).cloned() else { return };
        if self.scan.phase != Phase::Done || self.extras.contains_key(&drive.id) || !self.extras_asked.insert(drive.id.clone()) {
            return;
        }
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
        let generation = self.extras_generation;
        std::thread::spawn(move || {
            let root = key(&layout.drive.root);
            let mut disks = developer::virtual_disks(&Env::current());
            disks.retain(|d| inside(&key(&d.path), &root));
            let extras = Extras { facts: SystemFacts::read(&layout), wins: developer::quick_wins(&scan, &layout), disks };
            let _ = tx.send(Job::Extras { drive: drive.id, generation, extras });
        });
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
        let missing: Vec<PathBuf> =
            self.entries().into_iter().map(|i| i.path).filter(|p| !self.usage.contains_key(p) && !self.usage_asked.contains(p)).collect();
        if !missing.is_empty() {
            self.usage_asked.extend(missing.iter().cloned());
            if self.demo {
                for path in missing {
                    let used = demo::demo_usage(&path);
                    self.usage.insert(path, used);
                }
            } else {
                let tx = self.jobs_tx.clone();
                std::thread::spawn(move || {
                    let _ = tx.send(Job::Usage(browse::usage(&missing).into_iter().collect()));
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
    /// is known: a folder made in 2024 may hold files changed today.
    fn forget_folder_dates(&mut self) {
        let unmeasured: Vec<PathBuf> = self.usage.iter().filter(|(_, u)| !u.kind.telling()).map(|(p, _)| p.clone()).collect();
        for path in unmeasured {
            self.usage.remove(&path);
            self.usage_asked.remove(&path);
        }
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
        std::thread::spawn(move || {
            let culprit = if demo {
                std::thread::sleep(Duration::from_millis(350));
                demo::demo_culprit(category, &item.path, item.size, depth)
            } else {
                browse::find_culprit(&item.path, &cancel)
            };
            if !cancel.load(Ordering::Relaxed) {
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
            return self.refuse("Wait for the current removal to finish.");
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
        self.usage_asked.clear();
        self.extras.clear();
        self.extras_asked.clear();
        self.extras_generation += 1;
        self.forget_basket();

        let current = self.drives.get(self.drive).map(|d| d.id.clone());
        self.drives = if self.demo { demo::demo_drives() } else { drives::list_drives() };
        self.spaces =
            self.drives.iter().map(|d| (d.id.clone(), if self.demo { demo::demo_space(d) } else { drives::disk_space(d) })).collect();
        if self.drives.is_empty() {
            self.layout = None;
            self.note = Some(Note { text: "No drives found.".into(), error: true });
            return;
        }
        self.drive = current.and_then(|id| self.drives.iter().position(|d| d.id == id)).unwrap_or(0);
        self.load();
    }

    /// Works out the drive's layout, then shows its last scan or measures it.
    fn load(&mut self) {
        let Some(drive) = self.drives.get(self.drive).cloned() else { return };
        let layout = if self.demo { demo::demo_layout(&drive) } else { layout::layout_for(&drive) };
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
        self.scan_handle = handle;
    }

    fn reset_view(&mut self) {
        self.stack.clear();
        self.children.clear();
        self.listing = false;
        self.focus = None;
    }

    /// Shows another drive, by its id ("D:").
    pub fn open_drive(&mut self, id: &str) -> Result<(), String> {
        let Some(next) = self.drives.iter().position(|d| d.id == id) else {
            return self.refuse("That drive is not in the list.");
        };
        if self.busy() {
            return self.refuse("Wait for the current removal to finish.");
        }
        if next == self.drive {
            return Ok(());
        }
        // Keep what this drive's scan knows, removals included.
        if self.scan.phase == Phase::Done {
            self.scans.insert(self.drives[self.drive].id.clone(), self.scan.clone());
        }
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

    // ---- moving around ------------------------------------------------------------

    /// Shows a category in the detail panel, at its top level.
    pub fn select(&mut self, id: CategoryId) {
        if id == self.selected && self.stack.is_empty() {
            return;
        }
        self.stop_listing();
        self.drop_culprit_work();
        self.selected = id;
        self.reset_view();
        self.dirty = true;
    }

    fn label(&self, item: &Item) -> Label {
        self.label_in(item, self.selected)
    }

    fn label_in(&self, item: &Item, category: CategoryId) -> Label {
        classify(item, category, self.usage.get(&item.path), now_ms())
    }

    /// Every entry of the list on screen, including those past the limit.
    fn all_entries(&self) -> Vec<Item> {
        let list = if self.stack.is_empty() { self.scan.items(self.selected) } else { &self.children };
        if !self.junk_only {
            return list.to_vec();
        }
        list.iter().filter(|i| matches!(self.label(i).verdict, Verdict::Junk | Verdict::Unused)).cloned().collect()
    }

    /// What the detail panel shows, and so the only items the window may act on.
    fn entries(&self) -> Vec<Item> {
        let mut list = self.all_entries();
        list.truncate(MAX_ROWS);
        list
    }

    /// The one entry on screen whose path reads exactly like this, as the
    /// window was sent it. Names Windows allows but text cannot hold read
    /// the same once sent; if two such entries match, neither is picked.
    fn entry(&self, path: &str) -> Result<Item, &'static str> {
        let mut found = self.entries().into_iter().filter(|i| i.path.to_string_lossy() == path);
        match (found.next(), found.next()) {
            (Some(item), None) => Ok(item),
            (Some(_), Some(_)) => Err(UNCLEAR),
            _ => Err(NOT_LISTED),
        }
    }

    /// The entry on screen for a path from the window, or a refusal.
    fn listed(&mut self, path: &str) -> Result<Item, String> {
        self.entry(path).or_else(|why| self.refuse(why))
    }

    /// The open item: the one asked for, else the first on screen.
    fn focus_path(&self, entries: &[Item]) -> Option<PathBuf> {
        self.focus.clone().filter(|f| entries.iter().any(|i| i.path == *f)).or_else(|| entries.first().map(|i| i.path.clone()))
    }

    /// Bytes in the list on screen labelled junk, and labelled unused.
    fn reclaimable(&self) -> (u64, u64) {
        let list = if self.stack.is_empty() { self.scan.items(self.selected) } else { &self.children };
        let (mut junk, mut unused) = (0, 0);
        for item in list {
            match self.label(item).verdict {
                Verdict::Junk => junk += item.size,
                Verdict::Unused => unused += item.size,
                _ => {}
            }
        }
        (junk, unused)
    }

    /// Size of whatever the detail panel is looking at.
    fn scope_size(&self) -> u64 {
        self.stack.last().map(|l| l.size).unwrap_or_else(|| self.scan.size(self.selected))
    }

    pub fn set_junk_only(&mut self, on: bool) {
        self.junk_only = on;
        self.dirty = true;
    }

    /// Shows an item open, with its actions, and finds its culprit first.
    pub fn set_focus(&mut self, path: &str) -> Result<(), String> {
        let item = self.listed(path)?;
        self.focus = Some(item.path);
        self.dirty = true;
        Ok(())
    }

    /// Opens a folder from the list and measures what is inside.
    pub fn open(&mut self, path: &str) -> Result<(), String> {
        let item = self.listed(path)?;
        if !item.dir {
            return self.refuse("Only folders can be opened here; use Show in Explorer for files.");
        }
        self.note = None;
        self.open_item(&item, None);
        Ok(())
    }

    /// Opens a folder that is not necessarily in the current list.
    fn open_item(&mut self, item: &Item, highlight: Option<PathBuf>) {
        self.stop_listing();
        self.drop_culprit_work();
        self.stack.push(Level { path: item.path.clone(), size: item.size });
        self.focus = highlight;
        if self.demo {
            self.children = demo::demo_children(self.selected, &item.path, item.size, self.stack.len());
            self.listing = false;
        } else {
            self.children.clear();
            self.listing = true;
            self.list_version = 0;
            self.list_handle = Some(browse::list_folder(&item.path));
        }
        self.dirty = true;
    }

    /// Jumps to a level of the breadcrumb: None is the category itself.
    pub fn crumb(&mut self, level: Option<usize>) -> Result<(), String> {
        match level {
            None => {
                if !self.stack.is_empty() {
                    let left = self.stack.first().map(|l| l.path.clone());
                    self.stop_listing();
                    self.drop_culprit_work();
                    self.reset_view();
                    self.focus = left;
                    self.dirty = true;
                }
                Ok(())
            }
            Some(level) if level + 1 < self.stack.len() => {
                let target = self.stack[level].clone();
                let left = self.stack[level + 1].path.clone();
                self.stack.truncate(level);
                self.open_item(&Item { path: target.path, size: target.size, dir: true }, Some(left));
                Ok(())
            }
            Some(level) if level < self.stack.len() => Ok(()),
            Some(_) => self.refuse("That folder is not in the breadcrumb."),
        }
    }

    /// Opens every folder on the way to a listed folder's culprit and lands on it.
    pub fn go_to_culprit(&mut self, path: &str) -> Result<(), String> {
        let item = self.listed(path)?;
        let Some(CulpritState::Done(culprit)) = self.culprits.get(&item.path).cloned() else {
            return self.refuse("Still finding what is taking the space.");
        };
        if culprit.chain.is_empty() {
            return self.refuse("The space in this folder is spread out.");
        }
        let mut path = vec![item];
        path.extend(culprit.chain);
        let last = path.pop().expect("chain is not empty");
        // Land in the folder that holds the culprit, with the culprit open.
        let target = path.pop().expect("path has the item");
        for level in path {
            self.stack.push(Level { path: level.path, size: level.size });
        }
        self.open_item(&target, Some(last.path));
        Ok(())
    }

    // ---- acting on one item -------------------------------------------------------

    /// Why an item on screen cannot be removed, or None.
    fn blocked(&self, item: &Item) -> Option<String> {
        self.blocked_in(item, self.selected)
    }

    /// Why an item listed in a category cannot be removed, or None.
    fn blocked_in(&self, item: &Item, category: CategoryId) -> Option<String> {
        let Some(layout) = &self.layout else { return Some("Still working out this drive.".into()) };
        if let Some(why) = &layout.look_only {
            return Some(capitalize(why) + ".");
        }
        if category == CategoryId::System {
            return Some("Windows manages System data · the label says how to shrink it.".into());
        }
        if self.demo {
            // The made-up PC's folders are not on this one; go by the label instead.
            let label = self.label_in(item, category);
            return (label.verdict == Verdict::System).then(|| capitalize(&label.reason) + ".");
        }
        browse::cannot_remove(&item.path, layout)
    }

    /// How an item listed in a category is removed: a cache is deleted for
    /// good even when it is shown in another list (CapCut's cache, opened
    /// from Apps), as the Recycle Bin would free nothing.
    fn removal_category(&self, path: &Path, shown: CategoryId) -> CategoryId {
        self.layout.as_ref().map_or(shown, |l| browse::removal_category(path, shown, l))
    }

    fn deletes_for_good(&self, path: &Path, shown: CategoryId) -> bool {
        browse::deletes_for_good(self.removal_category(path, shown))
    }

    /// What answers a refusal that sends the person to Settings › Apps: the
    /// app's own uninstaller when the item is one app, else Settings › Apps.
    fn fix_for(&self, item: &Item, why_not: &str) -> Option<Fix> {
        if !why_not.to_lowercase().contains("settings › apps") {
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

    /// Opens Explorer with a listed item selected.
    pub fn reveal(&mut self, path: &str) -> Result<(), String> {
        let item = self.listed(path)?;
        if self.demo {
            self.say(format!("Demo: would show {} in Explorer.", self.short(&item.path)));
            return Ok(());
        }
        match browse::reveal(&item.path) {
            Ok(()) => {
                self.say(format!("Showing {} in Explorer.", self.display_name(&item.path)));
                Ok(())
            }
            Err(_) => self.refuse(format!("Could not show {} in Explorer.", self.short(&item.path))),
        }
    }

    /// Why nothing may start right now, or None.
    fn not_now(&self) -> Option<&'static str> {
        if self.busy() {
            Some("Wait for the current removal to finish.")
        } else if self.scan.phase != Phase::Done {
            Some("Wait for the scan to finish.")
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
            "This is the demo: nothing on this PC is touched."
        } else if self.dry_run {
            "Dry run is on: nothing is deleted, spacehound only shows what would happen."
        } else {
            return None;
        };
        Some(line.into())
    }

    /// A button's label, marked when pressing it only pretends:
    /// "Delete for good (dry run)".
    fn marked(&self, label: &str) -> String {
        if self.demo {
            format!("{label} (demo)")
        } else if self.dry_run {
            format!("{label} (dry run)")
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
        let shown = self.selected;
        let for_good = self.deletes_for_good(&item.path, shown);
        let name = self.display_name(&item.path);
        let target = Target::path(self.short(&item.path), size(self.whole_size(&item)));
        let (title, body, button) = if for_good {
            (
                format!("Delete {name} for good?"),
                "It is deleted for good. It does not go to the Recycle Bin and cannot be restored.",
                "Delete for good",
            )
        } else {
            (
                format!("Move {name} to the Recycle Bin?"),
                "It goes to the Recycle Bin. You can restore it from there; the space comes back once the Recycle Bin is emptied.",
                "Move to Recycle Bin",
            )
        };
        // A leftover app folder takes its old caches along: say so, as Caches lists them too.
        let body = match self.held_caches(&item) {
            0 => body.to_string(),
            _ => format!("{body} The caches inside it go with it."),
        };
        let (notice, button) = (self.notice(), self.marked(button));
        let token = self.hand_out(Ask::Remove { item, shown });
        Ok(Confirmation { token, title, targets: vec![target], body, notice, button, for_good })
    }

    /// Hands out a confirmation for uninstalling the app a listed item is.
    pub fn ask_uninstall(&mut self, path: &str) -> Result<Confirmation, String> {
        if self.busy() {
            return self.refuse("Wait for the current removal to finish.");
        }
        let item = self.listed(path)?;
        let Some(Fix::Uninstall(app)) = self.blocked(&item).and_then(|why| self.fix_for(&item, &why)) else {
            return self.refuse("spacehound knows no one app to uninstall here.");
        };
        let target = Target::path(self.short(&item.path), size(item.size));
        let name = app.name.clone();
        let (body, button) = if let Some(command) = &app.command {
            // Squirrel's uninstaller (Discord, Slack) asks nothing: this dialog is the only question.
            let what = if spacehound_core::apps::removes_at_once(command) {
                format!("{name}'s own uninstaller removes it right away, without asking again.")
            } else {
                format!("spacehound opens {name}'s own uninstaller. Some ask again first, others remove the app right away.")
            };
            (format!("{what} Rescan once it is done to see the space you got back."), "Uninstall")
        } else {
            (
                format!("{name} lists no uninstaller with Windows, so Settings › Apps opens and you uninstall it there."),
                "Open Settings › Apps",
            )
        };
        let (notice, button) = (self.notice(), self.marked(button));
        let token = self.hand_out(Ask::Uninstall { item, shown: self.selected, app });
        Ok(Confirmation { token, title: format!("Uninstall {name}?"), targets: vec![target], body, notice, button, for_good: false })
    }

    /// Opens a Windows tool a card points to. Opening deletes nothing, so a
    /// dry run opens it too; the demo only says what it would open.
    pub fn open_tool(&mut self, tool: Tool) -> Result<(), String> {
        if self.demo {
            self.say(format!("Demo: would open {}.", tool.name()));
            return Ok(());
        }
        let launch = tool.launch(&self.drive_id());
        self.launch(launch, String::new(), format!("Could not open {}", tool.name()));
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
            return self.refuse("Wait for the current removal to finish.");
        }
        if self.elevated {
            return self.refuse("spacehound already runs as administrator.");
        }
        if self.demo {
            self.say("Demo: would restart spacehound as administrator.");
            return Ok(false);
        }
        Ok(true)
    }

    /// Says why restarting as administrator did not happen.
    pub fn restart_failed(&mut self, why: &str) -> String {
        let text = format!("Still running without administrator rights: {why}.");
        self.note = Some(Note { text: text.clone(), error: true });
        text
    }

    /// Checks the categories can be cleared and hands out a confirmation for them.
    pub fn ask_clear(&mut self, ids: &[CategoryId]) -> Result<Confirmation, String> {
        if let Some(why) = self.not_now() {
            return self.refuse(why);
        }
        if ids.is_empty() {
            return self.refuse("Nothing to clear.");
        }
        let mut wanted = Vec::new();
        for id in CLEARABLE {
            if ids.contains(&id) {
                if !self.can_clear(id) {
                    return self.refuse(format!("{} cannot be cleared right now.", id.name()));
                }
                wanted.push(id);
            }
        }
        if wanted.len() != ids.len() {
            return self.refuse("Only caches and the Recycle Bin are cleared as a whole.");
        }
        let total: u64 = wanted.iter().map(|id| self.scan.size(*id)).sum();
        let targets = wanted
            .iter()
            .map(|id| Target {
                text: capitalize(what_it_clears(*id)),
                size: gb(self.scan.size(*id)),
                path: false,
                fate: None,
                failed: false,
            })
            .collect();
        let title = format!("Delete {} for good?", gb(total));
        let body = "This is deleted for good. Apps rebuild caches when they need them, and things in the Recycle Bin were already deleted. Nothing goes to the Recycle Bin and it cannot be undone. Things in use are left alone.";
        let (notice, button) = (self.notice(), self.marked("Delete for good"));
        let token = self.hand_out(Ask::Clear(wanted));
        Ok(Confirmation { token, title, targets, body: body.into(), notice, button, for_good: true })
    }

    /// Carries out a confirmation handed out earlier, after checking everything again.
    pub fn confirm(&mut self, token: u64) -> Result<(), String> {
        let Some(pending) = self.pending.take() else { return self.refuse("Nothing is waiting for an answer.") };
        let drive = self.drives.get(self.drive).map(|d| d.id.clone()).unwrap_or_default();
        if pending.token != token || pending.drive != drive || pending.at.elapsed() > CONFIRM_FOR {
            return self.refuse("That confirmation is out of date. Nothing was removed.");
        }
        // Opening an uninstaller removes nothing itself, so it need not wait for the scan.
        let removal = matches!(pending.ask, Ask::Remove { .. } | Ask::Clear(_) | Ask::Basket(_));
        if let Some(why) = self.not_now().filter(|_| removal) {
            return self.refuse(why);
        }
        match pending.ask {
            Ask::Uninstall { item, shown, app } => self.uninstall(item, shown, app)?,
            Ask::Remove { item, shown } => {
                let still_listed = shown == self.selected && self.entries().contains(&item);
                if !still_listed {
                    return self.refuse(NOT_LISTED);
                }
                if let Some(why) = self.blocked(&item) {
                    return self.refuse(why);
                }
                self.start_remove(item, shown);
            }
            Ask::Clear(ids) => {
                if let Some(id) = ids.iter().find(|id| !self.can_clear(**id)) {
                    return self.refuse(format!("{} cannot be cleared right now.", id.name()));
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
            return self.refuse("Wait for the current removal to finish.");
        }
        let still = shown == self.selected
            && self.entries().contains(&item)
            && self.blocked(&item).and_then(|why| self.fix_for(&item, &why)).is_some_and(|f| matches!(f, Fix::Uninstall(a) if a == app));
        if !still {
            return self.refuse(NOT_LISTED);
        }
        let name = app.name;
        let (launch, opens) = match app.command {
            Some(command) => (Launch::Command(command), format!("{name}'s uninstaller")),
            None => (Tool::Apps.launch(&self.drive_id()), Tool::Apps.name().to_string()),
        };
        if self.pretend() {
            let why = if self.demo { "Demo" } else { "Dry run" };
            self.say(format!("{why}: would open {opens}. Nothing was uninstalled."));
            return Ok(());
        }
        self.launch(launch, format!("Opened {opens} · rescan once {name} is uninstalled."), format!("Could not open {opens}"));
        Ok(())
    }

    /// Moves to the Recycle Bin or deletes for good, on a background thread.
    /// The core checks once more, right before acting, that the item may go.
    fn start_remove(&mut self, item: Item, shown: CategoryId) {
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
    fn removed(&mut self, item: Item, shown: CategoryId, for_good: bool, landed: Landed, space: Option<Space>, free: Option<FreeChange>) {
        self.removing = None;
        let name = self.display_name(&item.path);
        if self.dry_run && !self.demo {
            let verb = if for_good { "delete" } else { "move to the Recycle Bin" };
            self.say(format!("Dry run: would {verb} {name} ({}). Nothing was deleted.", size(item.size)));
            return;
        }
        let old_unmeasured = self.scan.unmeasured();
        let (fate, went) = self.account(&item, shown, for_good, landed);
        self.take_space(space, old_unmeasured);
        let amount = size(went);
        // What the drive itself says now, when it said anything.
        let change = free.map(|f| format!(" {}", f.words(false))).unwrap_or_default();
        let text = match fate {
            Fate::Lost => format!("Deleted {name} ({amount}): Windows did not keep it in the Recycle Bin.{change}"),
            Fate::Unsure => {
                format!("Removed {name} ({amount}): it went to the Recycle Bin, or Windows deleted it for good if it was too big for it.")
            }
            // A running app holds a file or two of its cache open.
            Fate::Partly { freed, left } => format!("Deleted {} of {name} · {left}.{change}", size(freed)),
            _ if self.demo => {
                let verb = if for_good { "deleted" } else { "moved to the Recycle Bin" };
                format!("Demo, nothing changed. Would have {verb} {name} ({amount}).")
            }
            Fate::Gone => format!("Deleted {name} ({amount}).{change}"),
            // The banner about the Recycle Bin says the rest.
            Fate::InBin => format!("Moved to the Recycle Bin: {name} ({amount})."),
        };
        self.say(text);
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
    fn whole_size(&self, item: &Item) -> u64 {
        if self.listed_whole(item) { item.size + self.held_caches(item) } else { item.size }
    }

    /// Takes a removed item out of the scan's lists, the basket and the
    /// quick wins, and shrinks the folders above it. Puts it in the Recycle
    /// Bin's list when it went there. The caches listed on their own inside
    /// it went along, so they leave their list too. Returns where it ended
    /// up, and how many bytes went with it.
    fn account(&mut self, item: &Item, shown: CategoryId, for_good: bool, landed: Landed) -> (Fate, u64) {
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
    fn shrink(&mut self, item: &Item, ci: usize, bytes: u64) {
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
    fn take_space(&mut self, space: Option<Space>, old_unmeasured: u64) {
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

    // ---- clearing whole categories -------------------------------------------------

    fn can_clear(&self, id: CategoryId) -> bool {
        self.layout.as_ref().is_some_and(|l| l.look_only.is_none()) && id.clearable() && self.scan.size(id) >= WORTH_CLEARING
    }

    /// The clearable categories worth clearing now, in the order they are suggested.
    fn safe_ids(&self) -> Vec<CategoryId> {
        if self.scan.phase != Phase::Done {
            return Vec::new();
        }
        CLEARABLE.into_iter().filter(|id| self.can_clear(*id)).collect()
    }

    fn start_clear(&mut self, ids: Vec<CategoryId>) {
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
        self.reset_view();
        let known: Vec<(CategoryId, Vec<Item>)> = ids.iter().map(|id| (*id, self.scan.items(*id).to_vec())).collect();
        let tx = self.jobs_tx.clone();
        let demo = self.demo;
        let dry_run = self.dry_run;
        std::thread::spawn(move || {
            for (id, known) in known {
                // The demo clears what its made-up scan lists; nothing is read.
                let items = if demo { known } else { clean::plan(id, &known, &layout) };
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

    fn clean_progress(&mut self, id: CategoryId, path: &Path, freed: u64) {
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

    fn clean_done(&mut self, id: CategoryId, skipped: Vec<&'static str>, left: Option<u64>, space: Option<Space>) {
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
            self.scan.items[ci].clear();
            self.freed += freed;
            if id == CategoryId::Trash {
                self.binned = false;
            }
        }
        let outcome = if dry_run { "would be cleared" } else { "cleared (estimated)" };
        let mut sentence = format!("{}: {} {outcome}.", id.name(), size(freed));
        if !skipped.is_empty() {
            let count = skipped.len();
            let mut whys = skipped;
            whys.sort_unstable();
            whys.dedup();
            let items = if count == 1 { "item was" } else { "items were" };
            sentence += &format!(" {count} {items} left alone ({}).", whys.join(", "));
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
        if let Some(drive) = self.drives.get(self.drive) {
            self.scans.insert(drive.id.clone(), self.scan.clone());
        }
        let prefix = if dry_run {
            "Dry run, nothing was deleted. "
        } else if self.demo {
            "Demo, nothing changed. "
        } else {
            ""
        };
        self.say(format!("{prefix}{}", clearing.done.join(" ")));
        self.dirty = true;
    }

    /// Turns pretending on or off. Not while something is being removed, and
    /// never off when spacehound was started with `--dry-run`.
    pub fn set_dry_run(&mut self, on: bool) -> Result<(), String> {
        if self.busy() {
            return self.refuse("Wait for the current removal to finish.");
        }
        if !on && self.dry_run_forced {
            return self
                .refuse("spacehound was started with --dry-run, so dry run stays on. Start it without --dry-run to delete for real.");
        }
        self.dry_run = on;
        self.pending = None;
        self.say(if on { "Dry run on: removing only shows what would happen." } else { "Dry run off: removing deletes for real." });
        Ok(())
    }
}

/// Removes one item the way its category is removed, right now, with the
/// core's own checks. Says where it went.
fn remove_now(path: &Path, category: CategoryId, layout: &Layout) -> Result<Landed, String> {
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

/// The first line of an error, kept short enough for one line on screen.
fn first_line(error: &str) -> String {
    error.lines().next().unwrap_or("").chars().take(160).collect()
}

fn capitalize(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map(|c| c.to_uppercase().collect::<String>() + chars.as_str()).unwrap_or_default()
}

/// "all caches", "everything in the Recycle Bin".
fn what_it_clears(id: CategoryId) -> &'static str {
    match id {
        CategoryId::Trash => "everything in the Recycle Bin",
        _ => "all caches",
    }
}

/// Reads a category id the window sent ("caches", "trash", ...).
pub fn parse_category(text: &str) -> Result<CategoryId, String> {
    CategoryId::ALL
        .into_iter()
        .find(|id| serde_json::to_value(id).ok().and_then(|v| v.as_str().map(|s| s == text)).unwrap_or(false))
        .ok_or_else(|| format!("Unknown category {text}."))
}

#[cfg(test)]
mod tests {
    use super::*;
    use spacehound_core::drives::DriveKind;
    use spacehound_core::layout::{LayoutParts, Root};
    use std::fs;

    /// Ticks until `done` holds, or fails after a few seconds.
    fn wait(engine: &mut Engine, done: impl Fn(&Engine) -> bool) {
        let start = Instant::now();
        while !done(engine) {
            assert!(start.elapsed() < Duration::from_secs(20), "timed out");
            engine.tick();
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn demo() -> Engine {
        let mut engine = Engine::new(Options { demo: true, dry_run: false, elevated: false });
        wait(&mut engine, |e| e.scan.phase == Phase::Done);
        engine
    }

    fn first_path(engine: &Engine) -> String {
        engine.entries()[0].path.to_string_lossy().into_owned()
    }

    #[test]
    fn reads_category_ids() {
        assert_eq!(parse_category("caches"), Ok(CategoryId::Caches));
        assert_eq!(parse_category("trash"), Ok(CategoryId::Trash));
        assert!(parse_category("Caches").is_err());
        assert!(parse_category("../etc").is_err());
    }

    #[test]
    fn refuses_paths_it_did_not_list() {
        let mut engine = demo();
        engine.select(CategoryId::Documents);
        assert!(engine.ask_remove("C:\\Windows").is_err());
        assert!(engine.open("C:\\Windows").is_err());
        assert!(engine.reveal("C:\\Windows").is_err());
        assert!(engine.go_to_culprit("C:\\Windows").is_err());
        assert!(engine.set_focus("C:\\Windows").is_err());
        assert!(engine.open_drive("Z:").is_err());
        assert!(engine.crumb(Some(3)).is_err());
        // Listed in another category is not enough.
        engine.select(CategoryId::Caches);
        let cache = first_path(&engine);
        engine.select(CategoryId::Documents);
        assert!(engine.ask_remove(&cache).is_err());
    }

    #[test]
    fn removes_only_with_the_matching_token() {
        let mut engine = demo();
        engine.select(CategoryId::Documents);
        let path = first_path(&engine);
        let ask = engine.ask_remove(&path).unwrap();
        assert!(!ask.for_good);
        assert!(ask.notice.as_deref().is_some_and(|n| n.contains("demo")), "{:?}", ask.notice);
        assert!(engine.confirm(ask.token + 1).is_err(), "a wrong token is refused");
        assert!(engine.confirm(ask.token).is_err(), "a refused answer uses the confirmation up");
        assert!(engine.removing.is_none());

        let ask = engine.ask_remove(&path).unwrap();
        engine.confirm(ask.token).unwrap();
        assert!(engine.confirm(ask.token).is_err(), "a token works once");
        wait(&mut engine, |e| e.removing.is_none());
        assert!(engine.entry(&path).is_err());
        assert!(engine.note.as_ref().unwrap().text.starts_with("Demo"));
        // In the Recycle Bin, the space is not back yet: the window says so.
        let bin = engine.view().bin.unwrap();
        assert!(bin.text.ends_with(" is in the Recycle Bin · empty it to get the space back") && bin.can_empty, "{}", bin.text);
    }

    #[test]
    fn keeps_system_data_and_clears_only_caches_and_the_bin() {
        let mut engine = demo();
        engine.select(CategoryId::System);
        let path = first_path(&engine);
        assert!(engine.ask_remove(&path).is_err());
        assert!(engine.ask_clear(&[CategoryId::Apps]).is_err());
        assert!(engine.ask_clear(&[CategoryId::Caches, CategoryId::System]).is_err());
        assert!(engine.ask_clear(&[]).is_err());

        let ask = engine.ask_clear(&[CategoryId::Caches, CategoryId::Trash]).unwrap();
        assert!(ask.for_good);
        engine.confirm(ask.token).unwrap();
        wait(&mut engine, |e| e.clearing.is_none());
        assert!(engine.scan.size(CategoryId::Caches) < WORTH_CLEARING);
        assert!(engine.scan.size(CategoryId::Trash) < WORTH_CLEARING);
        assert!(engine.view().safe.is_none());
    }

    #[test]
    fn dry_run_from_the_start_stays_on() {
        let mut engine = Engine::new(Options { demo: true, dry_run: true, elevated: false });
        assert!(engine.set_dry_run(false).is_err());
        assert!(engine.dry_run && engine.view().dry_run_forced);
        engine.set_dry_run(true).unwrap();

        let mut engine = demo();
        engine.set_dry_run(true).unwrap();
        engine.set_dry_run(false).unwrap();
        assert!(!engine.dry_run && !engine.view().dry_run_forced);
    }

    #[test]
    fn confirmations_list_what_goes_apart_from_the_sentence() {
        let mut engine = demo();
        engine.select(CategoryId::Documents);
        let item = engine.entries()[0].clone();
        let ask = engine.ask_remove(&item.path.to_string_lossy()).unwrap();
        assert_eq!(ask.targets.len(), 1);
        assert!(ask.targets[0].path);
        assert_eq!(ask.targets[0].text, engine.short(&item.path));
        assert_eq!(ask.targets[0].size, size(item.size));
        assert!(!ask.body.contains(&ask.targets[0].text), "the path is not repeated in the sentence");
        assert_eq!(ask.button, "Move to Recycle Bin (demo)");

        let ask = engine.ask_clear(&[CategoryId::Caches, CategoryId::Trash]).unwrap();
        let texts: Vec<&str> = ask.targets.iter().map(|t| t.text.as_str()).collect();
        assert_eq!(texts, ["All caches", "Everything in the Recycle Bin"]);
        assert!(ask.targets.iter().all(|t| !t.path && t.size.ends_with("GB")));
        assert_eq!(ask.button, "Delete for good (demo)");
        assert!(!ask.button.contains("Pretend"));
    }

    #[test]
    fn says_how_much_of_the_disk_and_what_the_tier_means() {
        let mut engine = demo();
        engine.select(CategoryId::Documents);
        let detail = engine.view().detail;
        assert!(detail.share.starts_with("about ") && detail.share.ends_with("% of the disk"), "{}", detail.share);
        assert!(detail.tier_about.contains("look before you remove"), "{}", detail.tier_about);
    }

    #[test]
    fn an_open_item_says_its_date_once() {
        let mut engine = demo();
        engine.select(CategoryId::Documents);
        engine.tick();
        let items = engine.view().detail.items;
        assert!(items.iter().any(|i| i.used.is_some()), "the demo dates its items");
        for item in items {
            assert!(!item.reason.contains(" ago") && !item.reason.contains(" in "), "{} · {:?}", item.reason, item.used);
        }
    }

    #[test]
    fn a_dry_run_says_so_across_the_top() {
        let mut engine = demo();
        engine.set_dry_run(true).unwrap();
        assert!(engine.view().dry_run_text.is_none(), "the demo has its own note");
        engine.demo = false;
        let text = engine.view().dry_run_text.unwrap();
        assert!(text.starts_with("Dry run · nothing is deleted or moved.") && text.contains("sidebar"), "{text}");
        engine.dry_run_forced = true;
        assert!(engine.view().dry_run_text.unwrap().contains("restarted without --dry-run"));
        engine.dry_run_forced = false;
        engine.set_dry_run(false).unwrap();
        assert!(engine.view().dry_run_text.is_none());
    }

    #[test]
    fn scan_progress_counts_from_when_the_scan_started() {
        let mut engine = Engine::new(Options { demo: true, dry_run: false, elevated: false });
        wait(&mut engine, |e| e.scan.past.is_some());
        let view = engine.view();
        assert!(view.scanning);
        assert!(view.progress.starts_with("Measuring · ") && view.progress.contains(" of about 431 GB · "), "{}", view.progress);
        // The demo's last scan took a known time, so it says how long is left.
        assert!(view.progress.ends_with(" left") || view.progress.ends_with("almost done"), "{}", view.progress);
        assert!(!view.progress.contains('%'), "{}", view.progress);
        let first = engine.scan_started;
        std::thread::sleep(Duration::from_millis(5));
        engine.rescan().unwrap();
        assert!(engine.scan_started > first, "a rescan starts the clock again");
        // Once measured, there is no clock.
        wait(&mut engine, |e| e.scan.phase == Phase::Done);
        assert!(engine.view().progress.is_empty());
    }

    #[test]
    fn a_folder_s_own_date_is_asked_again_once_it_is_measured() {
        use spacehound_core::classify::UsageKind;
        let mut engine = Engine::idle(Options { demo: true, dry_run: false, elevated: false });
        let own = PathBuf::from(r"C:\Users\you\AppData\Local\CapCut");
        let measured = PathBuf::from(r"C:\Users\you\AppData\Local\Discord");
        for (path, kind) in [(&own, UsageKind::FolderOnly), (&measured, UsageKind::Changed)] {
            engine.usage.insert(path.clone(), Usage { at: 1, kind });
            engine.usage_asked.insert(path.clone());
        }
        engine.forget_folder_dates();
        assert!(!engine.usage.contains_key(&own) && !engine.usage_asked.contains(&own));
        assert!(engine.usage.contains_key(&measured) && engine.usage_asked.contains(&measured));
    }

    /// Puts items with these names first in Documents and returns the paths as the window gets them.
    #[cfg(windows)]
    fn add_odd_names(engine: &mut Engine, names: &[&[u16]]) -> Vec<String> {
        use std::os::windows::ffi::OsStringExt;
        let docs = &mut engine.scan.items[CategoryId::Documents.index()];
        let mut sent = Vec::new();
        for name in names {
            let path = PathBuf::from("C:\\Users\\demo\\Documents").join(std::ffi::OsString::from_wide(name));
            sent.push(path.to_string_lossy().into_owned());
            docs.insert(0, Item { path, size: 900_000_000, dir: true });
        }
        engine.select(CategoryId::Documents);
        sent
    }

    /// A name with half a UTF-16 pair cannot be sent as text unchanged.
    #[cfg(windows)]
    #[test]
    fn acts_on_names_text_cannot_hold() {
        let mut engine = demo();
        let sent = add_odd_names(&mut engine, &[&[0x61, 0xD800]]);
        assert!(sent[0].ends_with('\u{FFFD}'));
        let ask = engine.ask_remove(&sent[0]).unwrap();
        engine.confirm(ask.token).unwrap();
        wait(&mut engine, |e| e.removing.is_none());
        assert!(engine.entry(&sent[0]).is_err());

        // Two such names read the same: neither is picked.
        let mut engine = demo();
        let sent = add_odd_names(&mut engine, &[&[0x62, 0xD800], &[0x62, 0xD801]]);
        assert_eq!(sent[0], sent[1]);
        assert_eq!(engine.entry(&sent[0]).unwrap_err(), UNCLEAR);
        assert!(engine.ask_remove(&sent[0]).is_err());
    }

    /// An engine looking at one cache folder inside the temp folder.
    fn on_temp_cache(base: &Path) -> Engine {
        on_temp(base, vec![Root::new(base.join("cache"), CategoryId::Caches)], CategoryId::Caches)
    }

    /// An engine measuring these folders inside the temp folder, showing a category.
    fn on_temp(base: &Path, roots: Vec<Root>, shown: CategoryId) -> Engine {
        let drive = Drive::new('C', "Windows", "NTFS", DriveKind::Data);
        let layout = Layout::new(LayoutParts {
            drive: drive.clone(),
            home: base.join("home"),
            roots,
            look_only: None,
            skip: vec![],
            protected: vec![],
            managed: vec![],
        });
        let mut engine = Engine::idle(Options { demo: false, dry_run: false, elevated: false });
        engine.drives = vec![drive];
        engine.scan_handle = Some(scan::start_scan(&layout));
        engine.layout = Some(layout);
        wait(&mut engine, |e| e.scan.phase == Phase::Done);
        engine.select(shown);
        engine
    }

    fn temp_base(name: &str) -> PathBuf {
        let base = std::env::temp_dir().join(format!("spacehound-desktop-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        base
    }

    fn path_of(engine: &Engine, name: &str) -> String {
        let item = engine.entries().into_iter().find(|i| spacehound_core::paths::name(&i.path) == name);
        item.unwrap_or_else(|| panic!("no {name}")).path.to_string_lossy().into_owned()
    }

    fn card<'a>(view: &'a View, name: &str) -> &'a view::ItemView {
        view.detail.items.iter().find(|i| i.name == name).unwrap_or_else(|| panic!("no card {name}"))
    }

    #[test]
    fn the_basket_adds_up_and_removes_everything_after_one_confirmation() {
        let mut engine = demo();
        engine.select(CategoryId::Documents);
        let docs: Vec<Item> = engine.entries().into_iter().take(2).collect();
        for item in &docs {
            engine.pick(&item.path.to_string_lossy(), true).unwrap();
        }
        engine.select(CategoryId::Caches);
        let cache = engine.entries()[0].clone();
        engine.pick(&cache.path.to_string_lossy(), true).unwrap();
        // Picking twice keeps one.
        engine.pick(&cache.path.to_string_lossy(), true).unwrap();
        let total = docs[0].size + docs[1].size + cache.size;
        let view = engine.view();
        assert_eq!(view.basket.as_ref().unwrap().text, format!("3 items · {}", gb(total)));
        assert!(view.detail.items[0].picked && view.detail.items[0].pickable);

        let ask = engine.ask_basket().unwrap();
        assert_eq!(ask.title, format!("Remove 3 items · {}?", gb(total)));
        assert_eq!(ask.button, "Remove 3 items (demo)");
        assert!(ask.for_good, "the cache is deleted for good");
        let fates: Vec<&str> = ask.targets.iter().map(|t| t.fate.as_deref().unwrap()).collect();
        assert_eq!(fates, ["Recycle Bin", "Recycle Bin", "deleted for good"], "what can be restored first");
        assert_eq!(ask.targets[0].text, engine.short(&docs[0].path));
        assert_eq!(ask.targets[2].size, size(cache.size));
        assert!(ask.body.starts_with("2 items go to the Recycle Bin") && ask.body.contains("1 item is deleted for good"), "{}", ask.body);

        let bin_before = engine.scan.size(CategoryId::Trash);
        engine.confirm(ask.token).unwrap();
        assert!(engine.busy() && engine.view().busy.unwrap().starts_with("Removing 1 of 3 · "));
        wait(&mut engine, |e| e.batch.is_none());
        assert!(engine.basket.is_empty() && engine.view().basket.is_none());
        assert_eq!(engine.scan.size(CategoryId::Trash), bin_before + docs[0].size + docs[1].size);

        let view = engine.view();
        let result = view.result.as_ref().unwrap();
        // Only the cache freed space: the rest is in the Recycle Bin.
        assert_eq!(result.title, format!("You freed {}", size(cache.size)));
        assert!(result.line.starts_with("C: is now ") && result.line.contains("% full · "), "{}", result.line);
        assert_eq!(result.items.len(), 3);
        assert!(result.notice.as_deref().is_some_and(|n| n.contains("demo")));
        let bin = result.bin.as_deref().unwrap();
        assert_eq!(bin, format!("{} is in the Recycle Bin · empty it to get the space back", size(engine.scan.size(CategoryId::Trash))));
        assert!(result.can_empty);
        // The same line stays across the top until the bin is emptied.
        assert_eq!(view.bin.as_ref().unwrap().text, bin);
        assert!(
            view.subtitle.contains(&format!(" · {} in the Recycle Bin · ", size(engine.scan.size(CategoryId::Trash)))),
            "{}",
            view.subtitle
        );

        let ask = engine.ask_clear(&[CategoryId::Trash]).unwrap();
        engine.confirm(ask.token).unwrap();
        wait(&mut engine, |e| e.clearing.is_none());
        assert!(engine.view().bin.is_none());
    }

    #[test]
    fn the_basket_takes_only_what_may_go_and_nothing_twice() {
        let mut engine = demo();
        engine.select(CategoryId::Documents);
        assert!(engine.pick("C:\\Windows", true).is_err());
        let code = path_of(&engine, "code");
        engine.open(&code).unwrap();
        let inner = engine.entries()[0].path.to_string_lossy().into_owned();
        engine.pick(&inner, true).unwrap();
        engine.crumb(None).unwrap();
        // The folder takes what was picked inside it along.
        engine.pick(&code, true).unwrap();
        assert_eq!(
            engine.basket.iter().map(|p| p.item.path.to_string_lossy().into_owned()).collect::<Vec<_>>(),
            std::slice::from_ref(&code)
        );
        engine.open(&code).unwrap();
        assert_eq!(engine.pick(&inner, true).unwrap_err(), "Its folder is already in the basket.");
        engine.crumb(None).unwrap();
        engine.pick(&code, false).unwrap();
        assert!(engine.basket.is_empty());

        // Not System data, not an installed app.
        engine.select(CategoryId::System);
        assert!(engine.pick(&first_path(&engine), true).is_err());
        engine.select(CategoryId::Apps);
        assert!(engine.pick(&path_of(&engine, "Steam"), true).is_err());
        assert!(!card(&engine.view(), "Steam").pickable);
        assert!(engine.ask_basket().is_err(), "nothing to remove");
    }

    #[test]
    fn a_basket_changed_after_asking_removes_nothing() {
        let mut engine = demo();
        engine.select(CategoryId::Documents);
        let items: Vec<String> = engine.entries().iter().take(2).map(|i| i.path.to_string_lossy().into_owned()).collect();
        engine.pick(&items[0], true).unwrap();
        let ask = engine.ask_basket().unwrap();
        engine.pick(&items[1], true).unwrap();
        assert!(engine.confirm(ask.token).unwrap_err().contains("basket changed"));
        assert!(engine.batch.is_none() && engine.basket.len() == 2);
    }

    #[test]
    fn the_basket_empties_when_the_drive_changes_or_a_rescan_starts() {
        let mut engine = demo();
        engine.select(CategoryId::Documents);
        engine.pick(&first_path(&engine), true).unwrap();
        engine.open_drive("D:").unwrap();
        assert!(engine.basket.is_empty());
        wait(&mut engine, |e| e.scan.phase == Phase::Done);
        engine.select(CategoryId::Documents);
        engine.pick(&first_path(&engine), true).unwrap();
        engine.rescan().unwrap();
        assert!(engine.basket.is_empty());
    }

    #[test]
    fn developer_quick_wins_go_in_the_basket_and_disks_say_how_to_shrink() {
        let mut engine = demo();
        engine.select(CategoryId::Developer);
        let quick = engine.view().detail.quick.unwrap();
        assert_eq!(quick.folders.len(), 5);
        let first = &quick.folders[0];
        assert_eq!((first.name.as_str(), first.reason), ("node_modules", "rebuilds with npm install"));
        assert_eq!(first.place, "~\\Documents\\code\\shop");
        assert!(first.used.as_deref().is_some_and(|u| u.starts_with("changed ")) && first.stale && first.why_not.is_none());
        assert_eq!(
            quick.disks.iter().map(|d| (d.name.as_str(), d.kind)).collect::<Vec<_>>(),
            [("Docker Desktop", "Docker disk"), ("Ubuntu", "WSL disk")]
        );
        assert!(quick.disks[1].steps.iter().any(|s| s.contains("wsl --shutdown")));
        assert!(quick.disks_title.as_deref().is_some_and(|t| t.contains("only shrink by hand")));

        engine.pick(&first.path, true).unwrap();
        assert!(engine.view().detail.quick.unwrap().folders[0].picked);
        // Your project's folder goes to the Recycle Bin, like your files.
        let ask = engine.ask_basket().unwrap();
        assert_eq!(ask.targets[0].fate.as_deref(), Some("Recycle Bin"));
        engine.confirm(ask.token).unwrap();
        wait(&mut engine, |e| e.batch.is_none());
        assert_eq!(engine.view().detail.quick.unwrap().folders.len(), 4, "gone from the quick wins");
        // Elsewhere, quick wins are not on screen and cannot be picked.
        let win = engine.extras().unwrap().wins[0].path.to_string_lossy().into_owned();
        engine.select(CategoryId::Caches);
        assert!(engine.pick(&win, true).is_err());
    }

    #[test]
    fn system_data_shows_what_it_is_made_of_and_the_tools_that_shrink_it() {
        let mut engine = demo();
        engine.select(CategoryId::System);
        let detail = engine.view().detail;
        assert!(detail.items.is_empty() && detail.empty.is_none() && !detail.filters);
        let parts = detail.system.unwrap();
        assert_eq!(detail.count, format!("{} parts", parts.len()));
        let part = |name: &str| parts.iter().find(|p| p.name == name).unwrap_or_else(|| panic!("no {name}"));
        let old = part("Previous Windows");
        assert_eq!(old.tools.iter().map(|t| t.id).collect::<Vec<_>>(), [Tool::StorageSense, Tool::DiskCleanup]);
        assert_eq!(old.tools[0].label, "Open Storage Sense");
        assert!(old.known && old.size.ends_with("GB") && old.pct.ends_with('%'));
        assert!(part("Hibernation file").tools.is_empty(), "powercfg is said, not run");
        assert_eq!(part("Restore points").size, "size needs administrator");
        assert_eq!(part("Component store").size, "not added up");
        assert_eq!(part("Component store").tools.iter().map(|t| t.id).collect::<Vec<_>>(), [Tool::DiskCleanup]);

        engine.open_tool(Tool::StorageSense).unwrap();
        assert_eq!(engine.note.as_ref().unwrap().text, "Demo: would open Storage Sense.");
        assert_eq!(Tool::parse("disk_cleanup"), Ok(Tool::DiskCleanup));
        assert!(Tool::parse("cmd").is_err());
    }

    /// What the stand-in launcher was asked to open.
    static LAUNCHED: std::sync::Mutex<Vec<Launch>> = std::sync::Mutex::new(Vec::new());

    fn record(what: &Launch) -> Result<(), String> {
        LAUNCHED.lock().unwrap().push(what.clone());
        Ok(())
    }

    #[test]
    fn installed_apps_come_with_their_uninstaller() {
        let mut engine = demo();
        engine.select(CategoryId::Apps);
        let discord = engine.entries().into_iter().find(|i| i.path.ends_with("Local\\Discord")).unwrap();
        let discord = discord.path.to_string_lossy().into_owned();
        let view = engine.view();
        let card = view.detail.items.iter().find(|i| i.path == discord).unwrap();
        assert_eq!(card.tag_text, "installed app");
        let fix = card.fix.as_ref().unwrap();
        assert!(fix.uninstall && fix.label == "Uninstall");
        // A program folder with no one app known: Settings › Apps.
        let steam = card_fix(&engine.view(), "Steam");
        assert_eq!((steam.label, steam.tool), ("Open Settings › Apps", Some(Tool::Apps)));
        assert!(engine.ask_uninstall(&path_of(&engine, "Steam")).is_err());

        let ask = engine.ask_uninstall(&discord).unwrap();
        assert_eq!(ask.title, "Uninstall Discord?");
        assert_eq!(ask.button, "Uninstall (demo)");
        // Discord's uninstaller (Squirrel's Update.exe) asks nothing: the dialog says so.
        assert!(!ask.for_good);
        assert_eq!(
            ask.body,
            "Discord's own uninstaller removes it right away, without asking again. Rescan once it is done to see the space you got back."
        );
        engine.confirm(ask.token).unwrap();
        assert_eq!(engine.note.as_ref().unwrap().text, "Demo: would open Discord's uninstaller. Nothing was uninstalled.");

        // On a real PC, the app's own uninstaller is opened, as Windows lists it.
        engine.demo = false;
        engine.launcher = record;
        engine.set_dry_run(true).unwrap();
        let ask = engine.ask_uninstall(&discord).unwrap();
        engine.confirm(ask.token).unwrap();
        assert!(engine.note.as_ref().unwrap().text.starts_with("Dry run: would open Discord's uninstaller."));
        engine.set_dry_run(false).unwrap();
        let ask = engine.ask_uninstall(&discord).unwrap();
        assert_eq!(ask.button, "Uninstall");
        engine.confirm(ask.token).unwrap();
        wait(&mut engine, |e| e.note.as_ref().is_some_and(|n| n.text.starts_with("Opened")));
        assert_eq!(engine.note.as_ref().unwrap().text, "Opened Discord's uninstaller · rescan once Discord is uninstalled.");
        let command = format!("\"{discord}\\Update.exe\" --uninstall");
        assert_eq!(*LAUNCHED.lock().unwrap(), [Launch::Command(command)]);
    }

    fn card_fix(view: &View, name: &str) -> view::FixView {
        let fix = card(view, name).fix.as_ref().unwrap_or_else(|| panic!("no fix for {name}"));
        view::FixView { label: fix.label, uninstall: fix.uninstall, tool: fix.tool }
    }

    #[test]
    fn restarting_as_administrator_is_offered_only_when_it_helps() {
        let mut engine = demo();
        assert!(!engine.view().can_elevate, "the demo has nothing more to read");
        assert_eq!(engine.may_restart(), Ok(false));
        engine.demo = false;
        assert!(engine.view().can_elevate);
        assert_eq!(engine.may_restart(), Ok(true));
        engine.elevated = true;
        assert!(!engine.view().can_elevate);
        assert!(engine.may_restart().is_err());
        engine.scan.blocked = vec![PathBuf::from("C:\\System Volume Information")];
        assert!(engine.view().unreadable.unwrap().contains("even as administrator"));
        assert!(engine.restart_failed("the prompt was turned down").starts_with("Still running without administrator rights"));
    }

    #[test]
    fn a_cache_opened_from_an_app_s_folder_is_emptied_for_good() {
        let base = temp_base("app-cache");
        let apps = base.join("apps");
        let cache = apps.join("Tool").join("Cache");
        fs::create_dir_all(&cache).unwrap();
        fs::write(cache.join("data_1"), vec![0u8; 4096]).unwrap();
        fs::write(apps.join("Tool").join("tool.exe"), b"exe").unwrap();
        let roots = vec![Root::new(apps.clone(), CategoryId::Apps), Root::named(cache.clone(), CategoryId::Caches, "Tool cache")];
        let mut engine = on_temp(&base, roots, CategoryId::Apps);
        engine.open(&path_of(&engine, "Tool")).unwrap();
        wait(&mut engine, |e| !e.listing);
        let view = engine.view();
        let item = card(&view, "Tool cache");
        assert!(item.for_good && item.remove_label == "Delete for good", "the Recycle Bin would free nothing");
        let ask = engine.ask_remove(&item.path).unwrap();
        assert_eq!(ask.title, "Delete Tool cache for good?");
        engine.confirm(ask.token).unwrap();
        wait(&mut engine, |e| e.removing.is_none());
        assert!(cache.is_dir() && fs::read_dir(&cache).unwrap().next().is_none(), "emptied, the folder kept");
        assert!(apps.join("Tool").join("tool.exe").exists());
        let note = &engine.note.as_ref().unwrap().text;
        assert!(note.starts_with("Deleted Tool cache (") && note.contains(" free"), "{note}");
        fs::remove_dir_all(&base).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn a_cache_emptied_but_for_a_file_in_use_counts_as_done() {
        use std::os::windows::fs::OpenOptionsExt;
        let base = temp_base("partly");
        let cache = base.join("apps").join("Tool").join("Cache");
        fs::create_dir_all(cache.join("Cache_Data")).unwrap();
        fs::write(cache.join("Cache_Data").join("data_1"), vec![0u8; 8192]).unwrap();
        fs::write(cache.join("index"), vec![0u8; 512]).unwrap();
        let roots = vec![Root::new(base.join("apps"), CategoryId::Apps), Root::named(cache.clone(), CategoryId::Caches, "Tool cache")];
        let mut engine = on_temp(&base, roots, CategoryId::Caches);
        assert_eq!(engine.scan.size(CategoryId::Caches), 8704);
        // The running app holds its index open.
        let held = fs::OpenOptions::new().read(true).share_mode(0).open(cache.join("index")).unwrap();
        let ask = engine.ask_remove(&cache.to_string_lossy()).unwrap();
        engine.confirm(ask.token).unwrap();
        wait(&mut engine, |e| e.removing.is_none());
        drop(held);
        let note = engine.note.clone().unwrap();
        let said = format!("Deleted {} of Tool cache · 1 item in use stays.", size(8192));
        assert!(!note.error && note.text.starts_with(&said), "{}", note.text);
        // Still listed, with what is left.
        let left: Vec<(PathBuf, u64)> = engine.scan.items(CategoryId::Caches).iter().map(|i| (i.path.clone(), i.size)).collect();
        assert_eq!(left, [(cache.clone(), 512)]);
        assert_eq!(engine.scan.size(CategoryId::Caches), 512);
        assert_eq!(engine.freed, 8192);
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn a_leftover_app_folder_takes_its_cache_along() {
        let mut engine = demo();
        engine.select(CategoryId::Apps);
        // Roaming\discord: Discord itself is installed in Local, this is what it left.
        let roaming = path_of(&engine, "discord");
        let cache = PathBuf::from(&roaming).join("Cache");
        let sized = |engine: &Engine, category: CategoryId, path: &Path| {
            engine.scan.items(category).iter().find(|i| i.path == path).map(|i| i.size).unwrap()
        };
        let (own, cached) = (sized(&engine, CategoryId::Apps, Path::new(&roaming)), sized(&engine, CategoryId::Caches, &cache));
        let (apps, caches, trash) =
            (engine.scan.size(CategoryId::Apps), engine.scan.size(CategoryId::Caches), engine.scan.size(CategoryId::Trash));
        let ask = engine.ask_remove(&roaming).unwrap();
        assert_eq!(ask.targets[0].size, size(own + cached), "what goes, its cache included");
        assert!(ask.body.ends_with("The caches inside it go with it."), "{}", ask.body);
        engine.confirm(ask.token).unwrap();
        wait(&mut engine, |e| e.removing.is_none());
        assert!(!engine.scan.items(CategoryId::Caches).iter().any(|i| i.path == cache), "its cache went with it");
        assert_eq!(engine.scan.size(CategoryId::Caches), caches - cached);
        assert_eq!(engine.scan.size(CategoryId::Apps), apps - own);
        assert_eq!(engine.scan.size(CategoryId::Trash), trash + own + cached);
        assert_eq!(
            engine.note.as_ref().unwrap().text,
            format!("Demo, nothing changed. Would have moved to the Recycle Bin discord ({}).", size(own + cached))
        );
    }

    #[test]
    fn a_real_basket_deletes_only_what_was_picked_and_says_what_the_drive_says() {
        let base = temp_base("basket");
        fs::create_dir_all(base.join("cache")).unwrap();
        for name in ["a.tmp", "b.tmp", "c.tmp"] {
            fs::write(base.join("cache").join(name), b"junk").unwrap();
        }
        let mut engine = on_temp_cache(&base);
        for name in ["a.tmp", "b.tmp"] {
            engine.pick(&path_of(&engine, name), true).unwrap();
        }
        let ask = engine.ask_basket().unwrap();
        assert!(ask.notice.is_none() && ask.button == "Remove 2 items");
        engine.confirm(ask.token).unwrap();
        wait(&mut engine, |e| e.batch.is_none());
        assert!(!base.join("cache").join("a.tmp").exists() && !base.join("cache").join("b.tmp").exists());
        assert!(base.join("cache").join("c.tmp").exists());
        let result = engine.view().result.unwrap();
        assert!(result.items.iter().all(|t| t.fate.as_deref() == Some("deleted for good") && !t.failed));
        // A few bytes are not something the drive notices.
        assert!(result.title.starts_with("You freed") || result.title == "Free space did not change", "{}", result.title);
        assert!(result.bin.is_none() && result.notice.is_none());
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn dry_run_deletes_nothing_and_real_runs_delete_only_what_was_listed() {
        let base = std::env::temp_dir().join(format!("spacehound-desktop-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(base.join("cache")).unwrap();
        fs::write(base.join("cache").join("old.tmp"), b"junk").unwrap();
        fs::write(base.join("keep.txt"), b"keep").unwrap();
        let mut engine = on_temp_cache(&base);
        engine.set_dry_run(true).unwrap();
        let old = base.join("cache").join("old.tmp").to_string_lossy().into_owned();

        assert!(engine.ask_remove(&base.join("keep.txt").to_string_lossy()).is_err());

        let ask = engine.ask_remove(&old).unwrap();
        assert!(ask.for_good && ask.notice.as_deref().is_some_and(|n| n.contains("Dry run")), "{:?}", ask.notice);
        assert_eq!(ask.button, "Delete for good (dry run)");
        engine.confirm(ask.token).unwrap();
        wait(&mut engine, |e| e.removing.is_none());
        assert!(base.join("cache").join("old.tmp").exists(), "a dry run deletes nothing");

        engine.set_dry_run(false).unwrap();
        let ask = engine.ask_remove(&old).unwrap();
        assert_eq!(ask.button, "Delete for good");
        assert!(ask.notice.is_none());
        engine.confirm(ask.token).unwrap();
        wait(&mut engine, |e| e.removing.is_none());
        assert!(!base.join("cache").join("old.tmp").exists());
        assert!(base.join("keep.txt").exists());
        fs::remove_dir_all(&base).unwrap();
    }
}
