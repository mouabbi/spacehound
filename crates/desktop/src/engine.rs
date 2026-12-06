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

mod view;

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

use serde::Serialize;
use spacehound_core::browse::{self, Culprit, ListHandle};
use spacehound_core::categories::{CLEARABLE, CategoryId, PerCategory};
use spacehound_core::classify::{Label, Usage, Verdict, classify, now_ms};
use spacehound_core::drives::{self, Drive, Space};
use spacehound_core::format::{gb, size, tilde};
use spacehound_core::layout::{self, Layout};
use spacehound_core::paths::{inside, key, name};
use spacehound_core::scan::{self, Item, Phase, ScanHandle, ScanSnapshot};
use spacehound_core::{clean, demo, recycle};

pub use view::View;

pub struct Options {
    /// A made-up PC: nothing on this one is read or deleted.
    pub demo: bool,
    /// Removals only pretend, for the whole session: like `--dry-run` in the
    /// terminal app, the window cannot turn it off.
    pub dry_run: bool,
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
}

enum Job {
    Removed { item: Item, category: CategoryId, for_good: bool, result: Result<Landed, String>, space: Option<Space> },
    CleanProgress { id: CategoryId, path: PathBuf, freed: u64 },
    CleanDone { id: CategoryId, skipped: Vec<&'static str>, left: Option<u64>, space: Option<Space> },
    Culprit { path: PathBuf, culprit: Culprit },
    Usage(Vec<(PathBuf, Usage)>),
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

/// What a confirmation is for.
#[derive(Clone)]
enum Ask {
    Remove { item: Item, category: CategoryId },
    Clear(Vec<CategoryId>),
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
    clearing: Option<Clearing>,
    pending: Option<Pending>,
    next_token: u64,
    note: Option<Note>,
    /// Estimated bytes cleared since the app started.
    freed: u64,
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
            clearing: None,
            pending: None,
            next_token: 1,
            note: None,
            freed: 0,
            jobs_tx,
            jobs,
        }
    }

    /// True when nothing is deleted for real.
    fn pretend(&self) -> bool {
        self.demo || self.dry_run
    }

    fn busy(&self) -> bool {
        self.removing.is_some() || self.clearing.is_some()
    }

    fn home(&self) -> PathBuf {
        self.layout.as_ref().map(|l| l.home.clone()).unwrap_or_else(layout::home_dir)
    }

    fn short(&self, path: &Path) -> String {
        tilde(path, &self.home())
    }

    /// The name to show for an item: its original name in the Recycle Bin.
    fn display_name(&self, path: &Path) -> String {
        if self.selected == CategoryId::Trash && self.stack.is_empty() && !self.demo { recycle::display_name(path) } else { name(path) }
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
            Job::Removed { item, category, for_good, result, space } => match result {
                Ok(landed) => self.removed(item, category, for_good, landed, space),
                Err(error) => {
                    self.removing = None;
                    let short: String = error.lines().next().unwrap_or("").chars().take(160).collect();
                    let name = self.display_name(&item.path);
                    let text =
                        if short.is_empty() { format!("Could not remove {name}.") } else { format!("Could not remove {name}: {short}") };
                    self.note = Some(Note { text, error: true });
                }
            },
            Job::CleanProgress { id, path, freed } => self.clean_progress(id, &path, freed),
            Job::CleanDone { id, skipped, left, space } => self.clean_done(id, skipped, left, space),
        }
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
        classify(item, self.selected, self.usage.get(&item.path), now_ms())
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

    /// Why an item cannot be removed, or None.
    fn blocked(&self, item: &Item) -> Option<String> {
        let Some(layout) = &self.layout else { return Some("Still working out this drive.".into()) };
        if let Some(why) = &layout.look_only {
            return Some(capitalize(why) + ".");
        }
        if self.selected == CategoryId::System {
            return Some("Windows manages System data · the label says how to shrink it.".into());
        }
        if self.demo {
            // The made-up PC has no installers to ask; go by the label instead.
            let label = self.label(item);
            return (label.verdict == Verdict::System).then(|| capitalize(&label.reason) + ".");
        }
        browse::cannot_remove(&item.path, layout)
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
        let category = self.selected;
        let for_good = browse::deletes_for_good(category);
        let name = self.display_name(&item.path);
        let target = Target { text: self.short(&item.path), size: size(item.size), path: true };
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
        let (notice, button) = (self.notice(), self.marked(button));
        let token = self.hand_out(Ask::Remove { item, category });
        Ok(Confirmation { token, title, targets: vec![target], body: body.into(), notice, button, for_good })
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
        let targets =
            wanted.iter().map(|id| Target { text: capitalize(what_it_clears(*id)), size: gb(self.scan.size(*id)), path: false }).collect();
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
        if let Some(why) = self.not_now() {
            return self.refuse(why);
        }
        match pending.ask {
            Ask::Remove { item, category } => {
                let still_listed = category == self.selected && self.entries().contains(&item);
                if !still_listed {
                    return self.refuse(NOT_LISTED);
                }
                if let Some(why) = self.blocked(&item) {
                    return self.refuse(why);
                }
                self.start_remove(item, category);
            }
            Ask::Clear(ids) => {
                if let Some(id) = ids.iter().find(|id| !self.can_clear(**id)) {
                    return self.refuse(format!("{} cannot be cleared right now.", id.name()));
                }
                self.start_clear(ids);
            }
        }
        Ok(())
    }

    /// Moves to the Recycle Bin or deletes for good, on a background thread.
    /// The core checks once more, right before acting, that the item may go.
    fn start_remove(&mut self, item: Item, category: CategoryId) {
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
                            Some(bin) => recycle::find_moved(&item.path, &bin).map_or(Landed::Gone, Landed::InBin),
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
        if self.dry_run && !self.demo {
            let verb = if for_good { "delete" } else { "move to the Recycle Bin" };
            self.say(format!("Dry run: would {verb} {name} ({}). Nothing was deleted.", size(item.size)));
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
            Landed::Gone if !for_good && !lost => Some(PathBuf::from("$Recycle.Bin").join(name.clone())),
            _ => None,
        };
        if let Some(path) = in_bin {
            // Still on disk, in the Recycle Bin now.
            let trash = CategoryId::Trash.index();
            self.scan.sizes[trash] += item.size;
            self.scan.measured = self.scan.measured.saturating_sub(taken) + item.size;
            self.scan.items[trash].push(Item { path, size: item.size, dir: item.dir });
            self.scan.items[trash].sort_by_key(|i| std::cmp::Reverse(i.size));
        } else {
            self.scan.measured = self.scan.measured.saturating_sub(taken);
            if !unsure {
                self.freed += item.size;
            }
        }

        if self.demo && for_good {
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
        self.dirty = true;
        let amount = size(item.size);
        let text = if lost {
            format!("Deleted {name} ({amount}): Windows did not keep it in the Recycle Bin.")
        } else if unsure {
            format!("Removed {name} ({amount}): it went to the Recycle Bin, or Windows deleted it for good if it was too big for it.")
        } else if self.demo {
            let verb = if for_good { "deleted" } else { "moved to the Recycle Bin" };
            format!("Demo, nothing changed. Would have {verb} {name} ({amount}).")
        } else if for_good {
            format!("Deleted {name} ({amount}).")
        } else {
            format!("Moved to the Recycle Bin: {name} ({amount}). Empty the Recycle Bin to get the space back.")
        };
        self.say(text);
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
        let mut engine = Engine::new(Options { demo: true, dry_run: false });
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
        let mut engine = Engine::new(Options { demo: true, dry_run: true });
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
        let mut engine = Engine::new(Options { demo: true, dry_run: false });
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
        let mut engine = Engine::idle(Options { demo: true, dry_run: false });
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
        let cache = base.join("cache");
        let drive = Drive::new('C', "Windows", "NTFS", DriveKind::Data);
        let layout = Layout::new(LayoutParts {
            drive: drive.clone(),
            home: base.join("home"),
            roots: vec![Root::new(cache, CategoryId::Caches)],
            look_only: None,
            skip: vec![],
            protected: vec![],
            managed: vec![],
        });
        let mut engine = Engine::idle(Options { demo: false, dry_run: false });
        engine.drives = vec![drive];
        engine.scan_handle = Some(scan::start_scan(&layout));
        engine.layout = Some(layout);
        wait(&mut engine, |e| e.scan.phase == Phase::Done);
        engine.select(CategoryId::Caches);
        engine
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
