//! What the interactive view knows and does: the drive on screen, its scan,
//! the folder being looked at, and every action. Slow work runs on background
//! threads; `tick` picks up their results.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

use spacehound_core::apps::{self, InstalledApps, installed_tag};
use spacehound_core::browse::{self, Culprit, ListHandle};
use spacehound_core::categories::{CLEARABLE, CategoryId};
use spacehound_core::classify::{Label, Usage, UsageKind, Verdict, classify_with, now_ms, program_reason};
use spacehound_core::developer::{self, DevFolder, VirtualDisk};
use spacehound_core::drives::{self, Drive, FreeChange, Space};
use spacehound_core::format::{gb, size, tilde};
use spacehound_core::layout::{self, Env, Layout};
use spacehound_core::paths::{at_or_inside, inside, key, name};
use spacehound_core::saved::{self, SavedScan};
use spacehound_core::scan::{self, Item, Phase, RecentScans, ScanHandle, ScanSnapshot};
use spacehound_core::shell::{self, Launch};
use spacehound_core::system_data::{self, PartKind, SystemFacts, SystemPart};
use spacehound_core::{clean, demo, recycle, t, tn};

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

/// How an installed app is uninstalled.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Uninstall {
    /// With its own uninstaller. Most ask before they remove anything;
    /// Squirrel's (Discord, Slack) removes the app at once.
    Own { name: String, command: String },
    /// From Settings › Apps, when its uninstaller is not known.
    Settings { name: String },
}

impl Uninstall {
    /// What the second press does: "uninstall CapCut", "uninstall Discord
    /// right away" (its uninstaller asks nothing more), "open Settings › Apps".
    pub fn words(&self) -> String {
        match self {
            Uninstall::Own { name, command } if apps::removes_at_once(command) => t!("uninstall.right_away", name = name),
            Uninstall::Own { name, .. } => t!("uninstall.own", name = name),
            Uninstall::Settings { .. } => t!("uninstall.open_settings").into(),
        }
    }
}

/// The Windows tools that shrink a part of System data, as the desktop app's
/// System data cards offer them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    StorageSense,
    DiskCleanup,
}

impl Tool {
    pub fn name(self) -> &'static str {
        match self {
            Tool::StorageSense => t!("tool.storage_sense"),
            Tool::DiskCleanup => t!("tool.disk_cleanup"),
        }
    }

    /// The key that opens it, and what the key says: "s open storage sense".
    pub fn key(self) -> (&'static str, &'static str) {
        match self {
            Tool::StorageSense => ("s", t!("key.storage_sense")),
            Tool::DiskCleanup => ("n", t!("key.disk_cleanup")),
        }
    }

    /// The tools a part's way to shrink names: "Storage Sense or Disk Cleanup › …".
    pub fn for_part(part: &SystemPart) -> Vec<Tool> {
        let shrink = part.shrink.unwrap_or_default();
        [Tool::StorageSense, Tool::DiskCleanup].into_iter().filter(|t| shrink.contains(t.name())).collect()
    }
}

/// The order of the list: s goes from one to the next.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Sort {
    /// Biggest first, the order the scan and the folder listings give.
    #[default]
    Size,
    /// Untouched longest first, so what is probably unused comes up; items
    /// without a telling date go last, biggest first.
    LastUsed,
    /// A to Z by the name shown.
    Name,
}

impl Sort {
    pub fn next(self) -> Sort {
        match self {
            Sort::Size => Sort::LastUsed,
            Sort::LastUsed => Sort::Name,
            Sort::Name => Sort::Size,
        }
    }

    /// What the list header says: "by size".
    pub fn words(self) -> &'static str {
        match self {
            Sort::Size => t!("sort.size"),
            Sort::LastUsed => t!("sort.last_used"),
            Sort::Name => t!("sort.name"),
        }
    }
}

/// Which items the list shows, by what they are: t goes from one to the next.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum ItemType {
    #[default]
    All,
    Videos,
    Archives,
    Installers,
    DiskImages,
    Folders,
}

const VIDEOS: &[&str] = &["mp4", "mkv", "mov", "avi", "wmv", "webm", "m4v", "flv", "mpg", "mpeg", "3gp", "mts", "m2ts", "vob"];
const ARCHIVES: &[&str] = &["zip", "rar", "7z", "tar", "gz", "tgz", "bz2", "xz", "zst", "cab"];
const INSTALLERS: &[&str] = &["msi", "msix", "msixbundle", "appx", "appxbundle", "msu"];
const DISK_IMAGES: &[&str] = &["iso", "img", "vhd", "vhdx", "vmdk", "qcow2", "vdi", "wim", "esd", "dmg"];

impl ItemType {
    pub fn next(self) -> ItemType {
        match self {
            ItemType::All => ItemType::Videos,
            ItemType::Videos => ItemType::Archives,
            ItemType::Archives => ItemType::Installers,
            ItemType::Installers => ItemType::DiskImages,
            ItemType::DiskImages => ItemType::Folders,
            ItemType::Folders => ItemType::All,
        }
    }

    /// What the list header says: "videos".
    pub fn words(self) -> &'static str {
        match self {
            ItemType::All => t!("type.all"),
            ItemType::Videos => t!("type.videos"),
            ItemType::Archives => t!("type.archives"),
            ItemType::Installers => t!("type.installers"),
            ItemType::DiskImages => t!("type.disk_images"),
            ItemType::Folders => t!("type.folders"),
        }
    }

    /// True when the item is of this type. Files go by their extension; an
    /// installer is also a program whose name says setup or install.
    pub fn matches(self, item: &Item) -> bool {
        let lower = name(&item.path).to_lowercase();
        let ext = lower.rsplit_once('.').map_or("", |(_, ext)| ext);
        let file_of = |list: &[&str]| !item.dir && list.contains(&ext);
        match self {
            ItemType::All => true,
            ItemType::Folders => item.dir,
            ItemType::Videos => file_of(VIDEOS),
            ItemType::Archives => file_of(ARCHIVES),
            ItemType::Installers => file_of(INSTALLERS) || (file_of(&["exe"]) && (lower.contains("setup") || lower.contains("install"))),
            ItemType::DiskImages => file_of(DISK_IMAGES),
        }
    }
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
        if self.selected == CategoryId::Trash && self.stack.is_empty() { recycle::display_name(path) } else { self.folder_name(path) }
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
        let layout = if self.opts.demo { demo::demo_layout(&drive) } else { layout::layout_for(&drive) };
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
        if id == self.selected && self.stack.is_empty() {
            self.set_pane(pane);
            return;
        }
        self.stop_listing();
        self.drop_culprit_work();
        self.confirm = None;
        self.selected = id;
        self.reset_view();
        self.pane = pane;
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

    /// True while System data is shown part by part, instead of as items.
    pub fn system_view(&self) -> bool {
        self.selected == CategoryId::System && self.stack.is_empty()
    }

    /// True while Developer is shown with its quick wins first.
    pub fn developer_view(&self) -> bool {
        self.selected == CategoryId::Developer && self.stack.is_empty()
    }

    /// What System data is made of, biggest first, while it is on screen.
    /// Empty until the scan is done and the drive's facts are read.
    pub fn system_parts(&self) -> Vec<SystemPart> {
        match (&self.system_facts, &self.layout) {
            (Some(facts), Some(layout)) if self.system_view() => system_data::breakdown(&self.scan, &layout.drive.root, facts),
            _ => Vec::new(),
        }
    }

    /// The folder a part of System data can be opened as, when it is one
    /// this account may read.
    pub fn part_folder(&self, part: &SystemPart) -> Option<Item> {
        let (path, bytes) = (part.path.as_ref()?, part.size?);
        let listed = self.scan.items(CategoryId::System).iter().any(|i| i.path == *path && i.dir);
        // Measured, so this account may read it; the demo has no such folder.
        let readable = self.system_facts.as_ref().is_some_and(|f| f.update_cache.is_some());
        let update_cache = part.kind == PartKind::UpdateCache && !self.opts.demo && readable;
        (listed || update_cache).then(|| Item { path: path.clone(), size: bytes, dir: true })
    }

    /// True for a developer quick win.
    pub fn is_win(&self, path: &Path) -> bool {
        self.wins.iter().any(|w| w.path == path)
    }

    /// Rows the list on screen has.
    fn row_count(&self) -> usize {
        if self.system_view() { self.system_parts().len() } else { self.entries().len() }
    }

    /// The list on screen before the junk filter: the opened folder's
    /// contents, or the category's items. Developer lists its quick wins
    /// first; System lists parts instead (see [`App::system_parts`]).
    fn listed(&self) -> Vec<Item> {
        if !self.stack.is_empty() {
            return self.children.clone();
        }
        if self.system_view() {
            return Vec::new();
        }
        let items = self.scan.items(self.selected);
        if !self.developer_view() {
            return items.to_vec();
        }
        let mut list: Vec<Item> = self.wins.iter().map(|w| Item { path: w.path.clone(), size: w.size, dir: true }).collect();
        list.extend(items.iter().filter(|i| !self.is_win(&i.path)).cloned());
        list
    }

    pub fn label(&self, item: &Item) -> Label {
        self.label_with(item, self.usage.get(&item.path))
    }

    /// The label for an item, with the given date.
    pub fn label_with(&self, item: &Item, usage: Option<&Usage>) -> Label {
        classify_with(item, self.selected, usage, now_ms(), &self.apps)
    }

    /// Every entry of the list on screen, including those past the drawing
    /// limit: only those of the type asked for, whose names contain the
    /// words searched for, and junk or unused ones with the junk filter on;
    /// in the order asked for.
    pub fn all_entries(&self) -> Vec<Item> {
        let mut list = self.listed();
        let words = self.search.to_lowercase();
        list.retain(|i| self.item_type.matches(i) && (words.is_empty() || self.display_name(&i.path).to_lowercase().contains(&words)));
        if self.junk_only {
            list.retain(|i| matches!(self.label(i).verdict, Verdict::Junk | Verdict::Unused));
        }
        self.sort_entries(&mut list);
        list
    }

    /// Puts the list in the order asked for. Sorting is stable, so equals
    /// stay biggest first; Developer's quick wins stay above its other items.
    fn sort_entries(&self, list: &mut [Item]) {
        let win_first = |item: &Item| self.developer_view() && self.is_win(&item.path);
        match self.sort {
            Sort::Size => {}
            Sort::LastUsed => {
                // Undated after dated: i64::MAX sorts last.
                let used = |item: &Item| self.usage.get(&item.path).filter(|u| u.kind.telling()).map_or(i64::MAX, |u| u.at);
                list.sort_by_cached_key(|item| (!win_first(item), used(item)));
            }
            Sort::Name => list.sort_by_cached_key(|item| (!win_first(item), self.display_name(&item.path).to_lowercase())),
        }
    }

    /// The length of the list before the search, the type and the junk filter.
    pub fn unfiltered_count(&self) -> usize {
        self.listed().len()
    }

    /// True when the list can be searched, sorted and filtered by type:
    /// every list but System data's parts.
    pub fn sortable(&self) -> bool {
        !self.system_view()
    }

    /// Opens the search line: the keys type into it from now on.
    pub fn open_search(&mut self) {
        if !self.sortable() {
            return;
        }
        self.confirm = None;
        self.searching = true;
        self.pane = Pane::List;
    }

    pub fn type_search(&mut self, c: char) {
        self.search.push(c);
        self.list_changed();
    }

    /// Takes the last character off the search; on an empty one, closes the line.
    pub fn erase_search(&mut self) {
        if self.search.pop().is_some() {
            self.list_changed();
        } else {
            self.searching = false;
        }
    }

    /// Closes the search line, keeping the list filtered by it.
    pub fn close_search(&mut self) {
        self.searching = false;
    }

    /// Empties the search and closes its line: the whole list again.
    pub fn clear_search(&mut self) {
        self.searching = false;
        if !self.search.is_empty() {
            self.search.clear();
            self.list_changed();
        }
    }

    /// Another list is on screen: the search was for the one before.
    fn forget_search(&mut self) {
        self.searching = false;
        self.search.clear();
    }

    /// The next order, with the highlighted item still highlighted.
    pub fn cycle_sort(&mut self) {
        if !self.sortable() {
            return;
        }
        let current = self.entries().get(self.row).map(|i| i.path.clone());
        self.sort = self.sort.next();
        self.confirm = None;
        self.row = current.and_then(|path| self.entries().iter().position(|i| i.path == path)).unwrap_or(0);
        self.scroll = 0;
        self.touch();
    }

    /// The next type of item to show.
    pub fn cycle_type(&mut self) {
        if !self.sortable() {
            return;
        }
        self.item_type = self.item_type.next();
        self.list_changed();
    }

    /// The list now holds other rows: back to its top.
    fn list_changed(&mut self) {
        self.confirm = None;
        self.row = 0;
        self.scroll = 0;
        self.touch();
    }

    /// What the detail pane draws.
    pub fn entries(&self) -> Vec<Item> {
        let mut list = self.all_entries();
        list.truncate(MAX_ROWS);
        list
    }

    /// Bytes in the list on screen labelled junk, and labelled unused.
    pub fn reclaimable(&self) -> (u64, u64) {
        let (mut junk, mut unused) = (0, 0);
        for item in &self.listed() {
            match self.label(item).verdict {
                Verdict::Junk => junk += item.size,
                Verdict::Unused => unused += item.size,
                _ => {}
            }
        }
        (junk, unused)
    }

    /// Size of whatever the detail pane is looking at.
    pub fn scope_size(&self) -> u64 {
        self.stack.last().map(|l| l.size).unwrap_or_else(|| self.scan.size(self.selected))
    }

    pub fn toggle_junk_only(&mut self) {
        self.confirm = None;
        self.junk_only = !self.junk_only;
        self.row = 0;
        self.scroll = 0;
        self.touch();
    }

    fn clamp_row(&mut self) {
        let count = self.row_count();
        self.row = self.row.min(count.saturating_sub(1));
    }

    pub fn move_row(&mut self, delta: isize) {
        let count = self.row_count();
        if count == 0 {
            return;
        }
        let row = (self.row as isize + delta).clamp(0, count as isize - 1) as usize;
        if row != self.row {
            self.confirm = None;
            self.row = row;
            self.touch();
        }
    }

    pub fn set_row(&mut self, row: usize) {
        if row != self.row {
            self.confirm = None;
        }
        self.row = row;
        self.pane = Pane::List;
        self.touch();
    }

    /// Opens the highlighted folder and measures what is inside.
    pub fn open(&mut self) {
        let item = if self.system_view() {
            self.system_parts().get(self.row).and_then(|part| self.part_folder(part))
        } else {
            self.entries().get(self.row).cloned()
        };
        let Some(item) = item else { return };
        if !item.dir || self.removing.is_some() {
            return;
        }
        self.note = None;
        self.open_item(&item, None);
    }

    /// The row of the category's top level that shows this path.
    fn top_row(&self, path: &Path) -> usize {
        if self.system_view() {
            self.system_parts().iter().position(|p| p.path.as_deref() == Some(path)).unwrap_or(0)
        } else {
            self.all_entries().iter().position(|i| i.path == path).unwrap_or(0)
        }
    }

    /// Opens a folder that is not necessarily in the current list.
    fn open_item(&mut self, item: &Item, highlight: Option<PathBuf>) {
        self.stop_listing();
        self.drop_culprit_work();
        self.confirm = None;
        self.forget_search();
        self.stack.push(Level { path: item.path.clone(), size: item.size });
        self.pane = Pane::List;
        self.row = 0;
        self.scroll = 0;
        if self.opts.demo {
            self.children = demo::demo_children(self.selected, &item.path, item.size, self.stack.len());
            self.listing = false;
            if let Some(target) = highlight {
                self.row = self.children.iter().position(|c| c.path == target).unwrap_or(0);
            }
        } else {
            self.children.clear();
            self.listing = true;
            self.list_highlight = highlight;
            self.list_version = 0;
            self.list_handle = Some(browse::list_folder(&item.path));
        }
        self.touch();
    }

    /// Goes up one folder; from the category's top level, back to the category list.
    pub fn back(&mut self) {
        self.confirm = None;
        if self.stack.is_empty() {
            self.pane = Pane::Sidebar;
            return;
        }
        self.stop_listing();
        self.drop_culprit_work();
        let left = self.stack.pop().expect("stack is not empty");
        match self.stack.pop() {
            None => {
                self.children.clear();
                self.listing = false;
                self.row = self.top_row(&left.path);
                self.scroll = 0;
                self.touch();
            }
            Some(parent) => {
                // Measure the parent again and land on the folder just left.
                self.open_item(&Item { path: parent.path, size: parent.size, dir: true }, Some(left.path));
            }
        }
    }

    /// Jumps to a level of the breadcrumb: None is the category itself.
    pub fn jump(&mut self, level: Option<usize>) {
        match level {
            None => {
                if self.stack.is_empty() {
                    return;
                }
                self.stop_listing();
                self.drop_culprit_work();
                self.confirm = None;
                self.reset_view();
                self.touch();
            }
            Some(level) if level + 1 < self.stack.len() => {
                let target = self.stack[level].clone();
                self.stack.truncate(level);
                self.open_item(&Item { path: target.path, size: target.size, dir: true }, None);
            }
            Some(_) => {}
        }
    }

    /// Opens every folder on the way to the highlighted folder's culprit and lands on it.
    pub fn go_to_culprit(&mut self) {
        let Some(item) = self.entries().get(self.row).cloned() else { return };
        let Some(CulpritState::Done(culprit)) = self.culprits.get(&item.path).cloned() else { return };
        if culprit.chain.is_empty() || self.removing.is_some() {
            return;
        }
        let mut path = vec![item];
        path.extend(culprit.chain);
        let last = path.pop().expect("chain is not empty");
        // Land in the folder that holds the culprit, with the culprit highlighted.
        let target = path.pop().expect("path has the item");
        for level in path {
            self.stack.push(Level { path: level.path, size: level.size });
        }
        self.open_item(&target, Some(last.path));
    }

    // ---- acting on one item -------------------------------------------------------

    /// Why an item cannot be removed, or None.
    pub fn blocked(&self, item: Option<&Item>) -> Option<String> {
        if self.selected == CategoryId::System {
            return Some(t!("refuse.system_data").into());
        }
        let Some(item) = item else { return Some(t!("note.nothing_selected").into()) };
        let Some(layout) = &self.layout else { return Some(t!("note.still_working").into()) };
        if let Some(why) = &layout.look_only {
            return Some(capitalize(why) + ".");
        }
        let why = if self.opts.demo {
            // The made-up PC has no installers to ask; go by the label
            // instead, as the desktop app does.
            let label = self.label(item);
            (label.verdict == Verdict::System).then(|| capitalize(&label.reason) + ".")
        } else {
            browse::cannot_remove(&item.path, layout)
        };
        // What always stops it first; then the saved results, which may be out of date.
        why.or_else(|| self.saved.is_some().then(|| refreshing().to_string()))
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

    /// What removing the item does: a cache is deleted for good wherever it
    /// is listed (CapCut's cache, opened from Apps), as moving it to the
    /// Recycle Bin would free nothing; anything else goes by its list.
    pub fn removal_category(&self, path: &Path) -> CategoryId {
        self.layout.as_ref().map_or(self.selected, |l| browse::removal_category(path, self.selected, l))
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

    /// How the highlighted item is uninstalled, when it is an installed app:
    /// with its own uninstaller when Windows lists one for its folder, else
    /// from Settings › Apps.
    pub fn uninstall_for(&self, item: &Item) -> Option<Uninstall> {
        if !item.dir || self.selected == CategoryId::System {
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
    fn removed(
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

    fn marked_done(&mut self, outcomes: Vec<(Mark, Result<Landed, String>)>, space: Option<Space>, change: Option<FreeChange>) {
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

    // ---- clearing a whole category -------------------------------------------------

    /// The next thing worth clearing, or None.
    pub fn suggestion(&self) -> Option<CategoryId> {
        if let Some(action) = &self.action {
            return Some(action.id);
        }
        if !self.settled() {
            return None;
        }
        CLEARABLE.into_iter().find(|id| self.scan.size(*id) >= WORTH_CLEARING)
    }

    pub fn can_clear(&self, id: CategoryId) -> bool {
        self.worth_clearing(id) && self.saved.is_none()
    }

    /// True when the category is one that is cleared as a whole and holds
    /// enough to bother, whether or not it can be cleared right now.
    pub fn worth_clearing(&self, id: CategoryId) -> bool {
        self.layout.as_ref().is_some_and(|l| l.look_only.is_none()) && id.clearable() && self.scan.size(id) >= WORTH_CLEARING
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
        self.reset_view();
        let tx = self.jobs_tx.clone();
        let demo = self.opts.demo;
        let known = self.scan.items(id).to_vec();
        std::thread::spawn(move || {
            let items = if demo { demo::demo_plan(id, &layout) } else { clean::plan(id, &known, &layout) };
            let _ = tx.send(Job::Planned { id, items });
        });
    }

    fn clean_queue_ready(&mut self, id: CategoryId, items: Vec<Item>) {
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

    fn clean_progress(&mut self, path: &Path, freed: u64) {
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

    fn clean_done(&mut self, id: CategoryId, skipped: Vec<&'static str>, left: Option<u64>, space: Option<Space>) {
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
            self.scan.items[ci].clear();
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

    /// Stops background work before quitting.
    pub fn stop(&mut self) {
        self.stop_work();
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

#[cfg(test)]
mod tests {
    use super::*;
    use spacehound_core::apps::InstalledApp;

    const GB: u64 = 1_000_000_000;

    /// The demo PC, measured; with `real`, its lists but a real run's words.
    fn measured(real: bool) -> App {
        let mut app = App::new(Options { demo: true, dry_run: false, drive: None });
        let start = Instant::now();
        while (app.scan.phase != Phase::Done || app.system_facts.is_none()) && start.elapsed() < Duration::from_secs(10) {
            app.tick();
            std::thread::sleep(Duration::from_millis(20));
        }
        app.opts.demo = !real;
        app
    }

    #[test]
    fn a_settled_screen_asks_for_no_redraws() {
        let mut app = measured(false);
        // Dates are read a moment after the scan; let that happen.
        let start = Instant::now();
        while app.lively() && start.elapsed() < Duration::from_secs(5) {
            app.tick();
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(!app.lively(), "nothing moves once the demo is measured");
        app.tick();
        assert!(!app.tick(), "an idle tick changes nothing");
        // A press that arms a confirmation counts down: the screen moves again.
        app.arm(Confirm::Admin);
        assert!(app.lively());
        app.confirm_at = Instant::now() - CONFIRM_FOR - Duration::from_millis(1);
        assert!(app.tick(), "the confirmation running out is a change");
        assert!(!app.lively());
    }

    fn item(app: &App, category: CategoryId, wanted: &str) -> Item {
        app.scan.items(category).iter().find(|i| name(&i.path) == wanted).cloned().unwrap_or_else(|| panic!("no {wanted}"))
    }

    fn mark(app: &App, item: &Item, category: CategoryId) -> Mark {
        let for_good = browse::deletes_for_good(category);
        Mark { item: item.clone(), name: app.folder_name(&item.path), category, for_good }
    }

    #[test]
    fn a_move_to_the_recycle_bin_says_it_frees_nothing_yet() {
        let mut app = measured(true);
        app.select(CategoryId::Documents, Pane::List);
        let thesis = item(&app, CategoryId::Documents, "thesis");
        let in_bin = PathBuf::from(r"C:\$Recycle.Bin\S-1-5-21-demo\$RA1B2C3");
        let change = FreeChange { before: 81 * GB, after: 81 * GB };
        let result = Ok(Landed::InBin(in_bin.clone()));
        let job =
            Job::Removed { item: thesis, category: CategoryId::Documents, for_good: false, result, space: None, change: Some(change) };
        app.finish(job);
        assert_eq!(
            app.note.as_deref(),
            Some("Moved thesis (1.2 GB) to the Recycle Bin · 8.3 GB is in the recycle bin · c in Recycle Bin to empty it.")
        );
        assert!(app.scan.items(CategoryId::Trash).iter().any(|i| i.path == in_bin));
    }

    #[test]
    fn a_deletion_says_what_the_drive_gained() {
        let mut app = measured(true);
        app.select(CategoryId::Caches, Pane::List);
        let npm = item(&app, CategoryId::Caches, "npm-cache");
        let change = FreeChange { before: 81 * GB, after: 82_600_000_000 };
        let job = Job::Removed {
            item: npm,
            category: CategoryId::Caches,
            for_good: true,
            result: Ok(Landed::Gone),
            space: None,
            change: Some(change),
        };
        app.finish(job);
        assert_eq!(app.note.as_deref(), Some("Deleted npm cache (1.6 GB) · 1.6 GB more free space · 82.6 GB free now."));
    }

    #[test]
    fn a_cache_opened_from_apps_is_removed_as_a_cache() {
        let mut app = measured(false);
        let cache = item(&app, CategoryId::Caches, "Cache");
        assert_eq!(app.folder_name(&cache.path), "CapCut cache");
        app.select(CategoryId::Apps, Pane::List);
        // Deleted for good: in the Recycle Bin it would free nothing.
        assert_eq!(app.removal_category(&cache.path), CategoryId::Caches);
        assert!(app.for_good(&cache.path));
        assert_eq!(app.removal_category(Path::new(r"C:\Users\you\AppData\Local\CapCut")), CategoryId::Apps);

        // Taken out of Caches, where the scan counted it, not out of Apps.
        let (apps, caches) = (app.scan.size(CategoryId::Apps), app.scan.size(CategoryId::Caches));
        let job = Job::Removed {
            item: cache.clone(),
            category: CategoryId::Caches,
            for_good: true,
            result: Ok(Landed::Gone),
            space: None,
            change: None,
        };
        app.finish(job);
        assert_eq!(app.scan.size(CategoryId::Apps), apps);
        assert_eq!(app.scan.size(CategoryId::Caches), caches - cache.size);
    }

    #[test]
    fn a_cache_emptied_but_for_a_file_in_use_counts_as_done() {
        let mut app = measured(true);
        app.select(CategoryId::Caches, Pane::List);
        let npm = item(&app, CategoryId::Caches, "npm-cache");
        let caches = app.scan.size(CategoryId::Caches);
        let change = FreeChange { before: 81 * GB, after: 82 * GB };
        let result = Ok(Landed::Partly { freed: GB, left: "1 item in use stays".into() });
        app.finish(Job::Removed {
            item: npm.clone(),
            category: CategoryId::Caches,
            for_good: true,
            result,
            space: None,
            change: Some(change),
        });
        assert_eq!(
            app.note.as_deref(),
            Some(format!("Deleted {} of npm cache · 1 item in use stays · 1.0 GB more free space · 82.0 GB free now.", size(GB)).as_str())
        );
        // Still listed, with what is left.
        assert_eq!(item(&app, CategoryId::Caches, "npm-cache").size, npm.size - GB);
        assert_eq!(app.scan.size(CategoryId::Caches), caches - GB);
        assert_eq!(app.freed, GB);
    }

    #[test]
    fn a_leftover_app_folder_takes_its_cache_along() {
        let mut app = measured(false);
        app.select(CategoryId::Apps, Pane::List);
        // Roaming\discord: Discord itself is installed in Local, this is what it left.
        let roaming = item(&app, CategoryId::Apps, "discord");
        let cache = app.scan.items(CategoryId::Caches).iter().find(|i| i.path == roaming.path.join("Cache")).cloned().unwrap();
        assert_eq!(app.blocked(Some(&roaming)), None);
        assert_eq!(app.whole_size(&roaming), roaming.size + cache.size);
        let (apps, caches, trash) = (app.scan.size(CategoryId::Apps), app.scan.size(CategoryId::Caches), app.scan.size(CategoryId::Trash));
        let job = Job::Removed {
            item: roaming.clone(),
            category: CategoryId::Apps,
            for_good: false,
            result: Ok(Landed::Gone),
            space: None,
            change: None,
        };
        app.finish(job);
        assert!(app.scan.items(CategoryId::Caches).iter().all(|i| i.path != cache.path), "its cache went with it");
        assert_eq!(app.scan.size(CategoryId::Caches), caches - cache.size);
        assert_eq!(app.scan.size(CategoryId::Apps), apps - roaming.size);
        assert_eq!(app.scan.size(CategoryId::Trash), trash + roaming.size + cache.size);
        let went = size(roaming.size + cache.size);
        assert_eq!(app.note, Some(format!("Demo, nothing changed. Would have moved to the Recycle Bin discord ({went}).")));
    }

    #[test]
    fn the_demo_refuses_its_installed_app_as_the_desktop_does() {
        let mut app = measured(false);
        app.select(CategoryId::Apps, Pane::List);
        let discord = item(&app, CategoryId::Apps, "Discord");
        assert_eq!(app.label(&discord).tag(), installed_tag());
        let why = app.blocked(Some(&discord)).unwrap();
        assert!(why.starts_with("Installed app · uninstall it"), "{why}");
        // Its own uninstaller, which removes it at once: the armed line says so.
        let how = app.uninstall_for(&discord).unwrap();
        assert_eq!(how.words(), "uninstall Discord right away");
        app.row = app.entries().iter().position(|i| i.path == discord.path).unwrap();
        app.remove_item();
        assert_eq!(app.note.as_deref(), Some(why.as_str()));
        assert!(app.marks.is_empty());
        app.toggle_mark();
        assert!(app.marks.is_empty(), "an installed app cannot be marked either");
    }

    #[test]
    fn removing_marked_items_says_what_happened_to_each() {
        let mut app = measured(true);
        let thesis = item(&app, CategoryId::Documents, "thesis");
        let npm = item(&app, CategoryId::Caches, "npm-cache");
        let zip = item(&app, CategoryId::Documents, "Archive.zip");
        let in_bin = PathBuf::from(r"C:\$Recycle.Bin\S-1-5-21-demo\$RA1B2C3");
        let outcomes = vec![
            (mark(&app, &thesis, CategoryId::Documents), Ok(Landed::InBin(in_bin))),
            (mark(&app, &npm, CategoryId::Caches), Ok(Landed::Gone)),
            (mark(&app, &zip, CategoryId::Documents), Err("Some of it is in use.".to_string())),
        ];
        app.marks = outcomes.iter().map(|(m, _)| m.clone()).collect();
        app.batch = Some((2, 3));
        let change = FreeChange { before: 81 * GB, after: 82_600_000_000 };
        app.finish(Job::MarkedDone { outcomes, space: None, change: Some(change) });
        assert_eq!(
            app.note.as_deref(),
            Some(
                "Removed 2 of 3 (2.8 GB) · 1.6 GB more free space · 82.6 GB free now · 8.3 GB is in the recycle bin · \
                 c in Recycle Bin to empty it · Archive.zip not removed: some of it is in use."
            )
        );
        assert!(app.marks.is_empty() && app.batch.is_none() && app.removing.is_none());
        assert!(app.scan.items(CategoryId::Documents).iter().all(|i| i.path != thesis.path));
        assert!(app.scan.items(CategoryId::Documents).iter().any(|i| i.path == zip.path), "the one left alone stays listed");

        // Nothing went: no free space to talk about.
        let outcomes = vec![(mark(&app, &zip, CategoryId::Documents), Err("It is not there any more.".to_string()))];
        app.finish(Job::MarkedDone { outcomes, space: None, change: Some(FreeChange { before: GB, after: GB }) });
        assert_eq!(app.note.as_deref(), Some("Could not remove the 1 marked · Archive.zip not removed: it is not there any more."));
    }

    #[test]
    fn removing_a_folder_drops_the_marks_and_quick_wins_inside_it() {
        let mut app = measured(false);
        app.select(CategoryId::Documents, Pane::List);
        let code = item(&app, CategoryId::Documents, "code");
        let inside_code = code.path.join("shop\\node_modules");
        assert!(app.wins.iter().any(|w| w.path == inside_code));
        app.marks.push(mark(&app, &Item { path: inside_code.clone(), size: GB, dir: true }, CategoryId::Developer));
        let job = Job::Removed {
            item: code,
            category: CategoryId::Documents,
            for_good: false,
            result: Ok(Landed::Gone),
            space: None,
            change: None,
        };
        app.finish(job);
        assert!(app.marks.is_empty());
        assert!(app.wins.iter().all(|w| w.path != inside_code) && app.scan.developer.iter().all(|w| w.path != inside_code));
    }

    #[test]
    fn an_app_with_its_own_uninstaller_opens_it() {
        let mut app = measured(true);
        app.opts.dry_run = true;
        let local = Path::new(r"C:\Users\you\AppData\Local");
        let command = format!(r#""{}\CapCut\Apps\uninst.exe""#, local.display());
        let capcut = InstalledApp { name: "CapCut".into(), folder: local.join(r"CapCut\Apps"), uninstall: Some(command.clone()) };
        let installed = Arc::new(InstalledApps::new(vec![capcut]));
        app.apps = installed.clone();
        app.layout = app.layout.take().map(|l| l.with_apps(installed));
        let folder = Item { path: local.join("CapCut"), size: 2 * GB, dir: true };
        app.scan.items[CategoryId::Apps.index()].insert(0, folder.clone());
        app.select(CategoryId::Apps, Pane::List);
        app.row = 0;
        assert_eq!(app.uninstall_for(&folder), Some(Uninstall::Own { name: "CapCut".into(), command }));
        // Inside the app: nothing to uninstall there.
        assert_eq!(app.uninstall_for(&Item { path: local.join(r"CapCut\Apps\resources"), size: 1, dir: true }), None);
        app.uninstall();
        assert_eq!(app.confirm, Some(Confirm::Uninstall(folder.path.clone())));
        app.uninstall();
        assert_eq!(app.note.as_deref(), Some("Dry run: would open the uninstaller of CapCut."));
    }
}

#[cfg(test)]
mod list_tests {
    use super::*;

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
