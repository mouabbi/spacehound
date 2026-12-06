//! What the interactive view knows and does: the drive on screen, its scan,
//! the folder being looked at, and every action. Slow work runs on background
//! threads; `tick` picks up their results.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

use spacehound_core::apps::{self, InstalledApps};
use spacehound_core::browse::{self, Culprit, ListHandle};
use spacehound_core::categories::{CLEARABLE, CategoryId};
use spacehound_core::classify::{Label, Usage, Verdict, classify_with, now_ms};
use spacehound_core::drives::{self, Drive, Space};
use spacehound_core::format::{size, tilde};
use spacehound_core::layout::{self, Layout};
use spacehound_core::paths::{inside, key, name};
use spacehound_core::scan::{self, Item, Phase, ScanHandle, ScanSnapshot};
use spacehound_core::{clean, demo, recycle};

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
}

enum Job {
    Removed { item: Item, category: CategoryId, for_good: bool, result: Result<Landed, String>, space: Option<Space> },
    Planned { id: CategoryId, items: Vec<Item> },
    CleanProgress { path: PathBuf, freed: u64 },
    CleanDone { id: CategoryId, skipped: Vec<&'static str>, left: Option<u64>, space: Option<Space> },
    Culprit { path: PathBuf, culprit: Culprit },
}

/// Longest list the detail pane draws.
pub const MAX_ROWS: usize = 150;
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

    scans: HashMap<String, ScanSnapshot>,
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
            scans: HashMap::new(),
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
    pub fn marker(&self) -> &'static str {
        if self.opts.demo {
            " (demo)"
        } else if self.opts.dry_run {
            " (dry run)"
        } else {
            ""
        }
    }

    pub fn home(&self) -> PathBuf {
        self.layout.as_ref().map(|l| l.home.clone()).unwrap_or_else(layout::home_dir)
    }

    pub fn short(&self, path: &Path) -> String {
        tilde(path, &self.home())
    }

    /// The name to show for an item: its original name in the Recycle Bin.
    pub fn display_name(&self, path: &Path) -> String {
        if self.selected == CategoryId::Trash && self.stack.is_empty() { recycle::display_name(path) } else { name(path) }
    }

    // ---- background work ------------------------------------------------------

    /// Picks up whatever the background threads finished. Called every frame.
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
                    self.touch();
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
            self.finish(job);
        }

        if self.confirm.is_some() && self.confirm_at.elapsed() > CONFIRM_FOR {
            self.confirm = None;
        }
        if self.enrich_due.is_some_and(|due| Instant::now() >= due) {
            self.enrich_due = None;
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
            Job::Removed { item, category, for_good, result, space } => match result {
                Ok(landed) => self.removed(item, category, for_good, landed, space),
                Err(error) => {
                    self.removing = None;
                    let short: String = error.lines().next().unwrap_or("").chars().take(120).collect();
                    let name = self.display_name(&item.path);
                    self.note = Some(if short.is_empty() {
                        format!("Could not remove {name}.")
                    } else {
                        format!("Could not remove {name}: {short}")
                    });
                }
            },
            Job::Planned { id, items } => self.clean_queue_ready(id, items),
            Job::CleanProgress { path, freed } => self.clean_progress(&path, freed),
            Job::CleanDone { id, skipped, left, space } => self.clean_done(id, skipped, left, space),
        }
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
        self.list_highlight = None;
    }

    fn stop_work(&mut self) {
        if let Some(handle) = self.scan_handle.take() {
            handle.cancel();
        }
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

        let current = self.drives.get(self.drive).map(|d| d.id.clone());
        self.drives = if self.opts.demo { demo::demo_drives() } else { drives::list_drives() };
        if self.drives.is_empty() {
            self.note = Some("No drives found.".into());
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
                    self.note = Some(format!("No drive matches {wanted}."));
                }
                asked.and_then(|id| self.drives.iter().position(|d| d.id == id)).unwrap_or(0)
            }
            None => 0,
        };
        self.first_load = false;
        self.load();
    }

    /// Works out the drive's layout, then shows its last scan or measures it.
    fn load(&mut self) {
        let Some(drive) = self.drives.get(self.drive).cloned() else { return };
        let layout = if self.opts.demo { demo::demo_layout(&drive) } else { layout::layout_for(&drive) };
        // Read again by layout_for, so an app installed since is seen.
        self.apps = if self.opts.demo { Arc::default() } else { apps::installed() };
        let handle = if let Some(cached) = self.scans.get(&drive.id) {
            self.scan = cached.clone();
            self.touch();
            None
        } else if self.opts.demo {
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
        self.row = 0;
        self.scroll = 0;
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
        // Keep what this drive's scan knows, removals included.
        if self.scan.phase == Phase::Done {
            self.scans.insert(self.drives[self.drive].id.clone(), self.scan.clone());
        }
        self.stop_work();
        self.drive = next;
        self.scan = ScanSnapshot::default();
        self.note = None;
        self.reset_view();
        self.pane = Pane::Sidebar;
        self.load();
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
        if pane == Pane::List && self.entries().is_empty() {
            return;
        }
        self.pane = pane;
    }

    pub fn label(&self, item: &Item) -> Label {
        self.label_with(item, self.usage.get(&item.path))
    }

    /// The label for an item, with the given date.
    pub fn label_with(&self, item: &Item, usage: Option<&Usage>) -> Label {
        classify_with(item, self.selected, usage, now_ms(), &self.apps)
    }

    /// Every entry of the list on screen, including those past the drawing limit.
    pub fn all_entries(&self) -> Vec<Item> {
        let list = if self.stack.is_empty() { self.scan.items(self.selected) } else { &self.children };
        if !self.junk_only {
            return list.to_vec();
        }
        list.iter().filter(|i| matches!(self.label(i).verdict, Verdict::Junk | Verdict::Unused)).cloned().collect()
    }

    /// What the detail pane draws.
    pub fn entries(&self) -> Vec<Item> {
        let mut list = self.all_entries();
        list.truncate(MAX_ROWS);
        list
    }

    /// Bytes in the list on screen labelled junk, and labelled unused.
    pub fn reclaimable(&self) -> (u64, u64) {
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
        let count = self.entries().len();
        self.row = self.row.min(count.saturating_sub(1));
    }

    pub fn move_row(&mut self, delta: isize) {
        let count = self.entries().len();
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
        let Some(item) = self.entries().get(self.row).cloned() else { return };
        if !item.dir || self.removing.is_some() {
            return;
        }
        self.note = None;
        self.open_item(&item, None);
    }

    /// Opens a folder that is not necessarily in the current list.
    fn open_item(&mut self, item: &Item, highlight: Option<PathBuf>) {
        self.stop_listing();
        self.drop_culprit_work();
        self.confirm = None;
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
                self.row = self.all_entries().iter().position(|i| i.path == left.path).unwrap_or(0);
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
        let Some(item) = item else { return Some("Nothing selected.".into()) };
        let Some(layout) = &self.layout else { return Some("Still working out this drive.".into()) };
        if let Some(why) = &layout.look_only {
            return Some(capitalize(why) + ".");
        }
        if self.selected == CategoryId::System {
            return Some("Windows manages System data · the label says how to shrink it.".into());
        }
        if self.opts.demo {
            // The made-up PC has no installers to ask; go by the label
            // instead, as the desktop app does.
            let label = self.label(item);
            return (label.verdict == Verdict::System).then(|| capitalize(&label.reason) + ".");
        }
        browse::cannot_remove(&item.path, layout)
    }

    pub fn reveal(&mut self) {
        let Some(item) = self.entries().get(self.row).cloned() else { return };
        if self.opts.demo {
            self.note = Some(format!("Demo: would show {} in Explorer.", self.short(&item.path)));
            return;
        }
        self.note = Some(match browse::reveal(&item.path) {
            Ok(()) => format!("Showing {} in Explorer.", self.display_name(&item.path)),
            Err(_) => format!("Could not show {} in Explorer.", self.short(&item.path)),
        });
    }

    fn arm(&mut self, confirm: Confirm) {
        self.confirm = Some(confirm);
        self.confirm_at = Instant::now();
    }

    /// First press arms, a second press within a few seconds removes.
    pub fn remove_item(&mut self) {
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
        let category = self.selected;
        let for_good = browse::deletes_for_good(category);
        let pretend = self.pretend();
        let Some(layout) = self.layout.clone() else { return };
        self.removing = Some(item.path.clone());
        self.note = None;
        let tx = self.jobs_tx.clone();
        std::thread::spawn(move || {
            let (result, space) = if pretend {
                std::thread::sleep(Duration::from_millis(450));
                (Ok(Landed::Gone), None)
            } else {
                let result = if for_good {
                    browse::delete_for_good(&item.path, category, &layout).map(|_| Landed::Gone)
                } else {
                    browse::move_to_recycle_bin(&item.path, &layout).map(|_| {
                        // The first thing moved on a drive creates its bin folder, so look again.
                        let bin = layout.roots_of(CategoryId::Trash).next().map(|r| r.path.clone());
                        match bin.or_else(|| recycle::bin_folder(&layout.drive.root)) {
                            Some(bin) => find_in_bin(&item.path, &bin).map_or(Landed::Gone, Landed::InBin),
                            None => Landed::Unsure,
                        }
                    })
                };
                (result, Some(drives::disk_space(&layout.drive)))
            };
            let _ = tx.send(Job::Removed { item, category, for_good, result, space });
        });
    }

    /// Takes a removed item out of every list that holds it, and shrinks the folders above it.
    fn removed(&mut self, item: Item, category: CategoryId, for_good: bool, landed: Landed, space: Option<Space>) {
        self.removing = None;
        let name = self.display_name(&item.path);
        // Moved, but not found in this account's Recycle Bin afterwards:
        // Windows deleted it for good (too big for the bin).
        let lost = !for_good && !self.pretend() && matches!(landed, Landed::Gone);
        let unsure = matches!(landed, Landed::Unsure);
        if self.opts.dry_run && !self.opts.demo {
            let verb = if for_good { "delete" } else { "move to the Recycle Bin" };
            self.note = Some(format!("Dry run: would {verb} {name} ({}).", size(item.size)));
            return;
        }

        browse::forget_sizes(&item.path);
        let item_key = key(&item.path);
        self.culprits.retain(|path, _| {
            let path_key = key(path);
            !(path_key == item_key || inside(&item_key, &path_key))
        });

        let old_unmeasured = self.scan.unmeasured();
        let ci = category.index();
        let before = self.scan.sizes[ci];
        self.scan.items[ci].retain(|i| i.path != item.path);
        for i in &mut self.scan.items[ci] {
            if inside(&item_key, &key(&i.path)) {
                i.size = i.size.saturating_sub(item.size);
            }
        }
        self.scan.sizes[ci] = before.saturating_sub(item.size);
        let taken = before - self.scan.sizes[ci];
        for level in &mut self.stack {
            level.size = level.size.saturating_sub(item.size);
        }

        // Where the item is in the Recycle Bin now; the demo makes one up.
        let in_bin = match landed {
            Landed::InBin(path) => Some(path),
            Landed::Gone if !for_good && !lost => Some(PathBuf::from("$Recycle.Bin").join(paths_name(&item.path))),
            _ => None,
        };
        if let Some(path) = in_bin {
            // Still on disk, in the Recycle Bin now.
            let trash = CategoryId::Trash.index();
            self.scan.sizes[trash] += item.size;
            self.scan.measured = self.scan.measured.saturating_sub(taken) + item.size;
            self.scan.items[trash].push(Item { path, size: item.size, dir: item.dir });
            self.scan.items[trash].sort_by_key(|item| std::cmp::Reverse(item.size));
        } else {
            self.scan.measured = self.scan.measured.saturating_sub(taken);
            // Where it went is unknown: the drive's free space tells the rest.
            if !unsure {
                self.freed += item.size;
            }
        }

        if self.opts.demo && for_good {
            let taken = item.size.min(self.scan.space.used);
            self.scan.space.used -= taken;
            self.scan.space.available += taken;
        } else if !self.pretend() {
            if let Some(space) = space.filter(|s| s.total > 0) {
                self.scan.space = space;
            }
            let now_unmeasured = self.scan.unmeasured();
            let system = &mut self.scan.sizes[CategoryId::System.index()];
            *system = (*system as i128 + now_unmeasured as i128 - old_unmeasured as i128).max(0) as u64;
        }

        if !self.stack.is_empty() {
            self.children.retain(|c| c.path != item.path);
        }
        self.clamp_row();
        if lost {
            self.note = Some(format!("Deleted {name} ({}): Windows did not keep it in the Recycle Bin.", size(item.size)));
            self.touch();
            return;
        }
        if unsure {
            self.note = Some(format!(
                "Removed {name} ({}): it went to the Recycle Bin, or Windows deleted it for good if it was too big for it.",
                size(item.size)
            ));
            self.touch();
            return;
        }
        let prefix = if self.pretend() {
            format!("Demo, nothing changed. Would have {}", if for_good { "deleted" } else { "moved to the Recycle Bin" })
        } else if for_good {
            "Deleted".into()
        } else {
            "Moved to the Recycle Bin:".into()
        };
        let tail = if for_good || self.pretend() { "" } else { " Empty the Recycle Bin to get the space back." };
        self.note = Some(format!("{prefix} {name} ({}).{tail}", size(item.size)));
        self.touch();
    }

    // ---- clearing a whole category -------------------------------------------------

    /// The next thing worth clearing, or None.
    pub fn suggestion(&self) -> Option<CategoryId> {
        if let Some(action) = &self.action {
            return Some(action.id);
        }
        if self.scan.phase != Phase::Done {
            return None;
        }
        CLEARABLE.into_iter().find(|id| self.scan.size(*id) >= WORTH_CLEARING)
    }

    pub fn can_clear(&self, id: CategoryId) -> bool {
        self.layout.as_ref().is_some_and(|l| l.look_only.is_none()) && id.clearable() && self.scan.size(id) >= WORTH_CLEARING
    }

    /// First press arms, a second press within a few seconds clears.
    pub fn press(&mut self, id: CategoryId) {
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
        }
        let outcome = if dry_run { "would be cleared" } else { "cleared (estimated)" };
        let mut note = format!("{}: {} {outcome}.", id.name(), size(freed));
        if !skipped.is_empty() {
            let count = skipped.len();
            let mut whys = skipped;
            whys.sort_unstable();
            whys.dedup();
            let items = if count == 1 { "item was" } else { "items were" };
            note += &format!(" {count} {items} left alone ({}).", whys.join(", "));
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

/// "Read-only drive" from "read-only drive".
fn capitalize(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map(|c| c.to_uppercase().collect::<String>() + chars.as_str()).unwrap_or_default()
}

fn paths_name(path: &Path) -> String {
    name(path)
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
