//! Measures a drive: every root is opened, every folder in it measured in
//! parallel, and the result is added up per category while the screen watches.

use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use rayon::prelude::*;
use serde::Serialize;

use crate::categories::{CategoryId, PerCategory};
use crate::drives::{Space, disk_space};
use crate::history::{self, Estimate, PastScan};
use crate::layout::Layout;
use crate::paths::{key, name};
use crate::sys::{file_bytes, is_link};

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Item {
    pub path: PathBuf,
    pub size: u64,
    /// True for folders, which can be opened for a closer look.
    pub dir: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Phase {
    Scanning,
    Done,
}

#[derive(Clone, Debug)]
pub struct ScanSnapshot {
    pub phase: Phase,
    pub space: Space,
    /// Sum of what was measured, before unmeasured space is added to System data.
    pub measured: u64,
    pub sizes: PerCategory<u64>,
    /// Measured items per category, largest first.
    pub items: PerCategory<Vec<Item>>,
    /// Path being measured right now.
    pub current: String,
    /// Folders this account may not read.
    pub blocked: Vec<PathBuf>,
    /// The last full scan of this drive, when one finished before: how long
    /// this one will probably take. See [`ScanSnapshot::estimate`].
    pub past: Option<PastScan>,
}

impl Default for ScanSnapshot {
    fn default() -> Self {
        ScanSnapshot {
            phase: Phase::Scanning,
            space: Space::default(),
            measured: 0,
            sizes: [0; 9],
            items: std::array::from_fn(|_| Vec::new()),
            current: String::new(),
            blocked: Vec::new(),
            past: None,
        }
    }
}

impl ScanSnapshot {
    pub fn size(&self, category: CategoryId) -> u64 {
        self.sizes[category.index()]
    }

    pub fn items(&self, category: CategoryId) -> &[Item] {
        &self.items[category.index()]
    }

    /// What the drive reports as used beyond what the scan measured.
    pub fn unmeasured(&self) -> u64 {
        self.space.used.saturating_sub(self.measured)
    }

    /// How far along this scan is after `elapsed`, judged by how long the
    /// last scan of the drive took. None when there was no last scan.
    pub fn estimate(&self, elapsed: Duration) -> Option<Estimate> {
        self.past.as_ref().map(|past| history::estimate(past, self.measured, elapsed))
    }

    fn add(&mut self, category: CategoryId, bytes: u64) {
        self.sizes[category.index()] += bytes;
        self.measured += bytes;
    }

    pub fn sort(&mut self) {
        for list in &mut self.items {
            list.sort_by_key(|item| std::cmp::Reverse(item.size));
        }
    }
}

/// Bytes in a folder and everything inside it, the newest change in there,
/// and whether the folder itself could not be read. Links and junctions are
/// not followed.
pub struct Measure {
    pub bytes: u64,
    pub denied: bool,
    /// The latest modified time of anything inside, in milliseconds since
    /// 1970: what "last changed" means for a folder. A folder's own time only
    /// moves when something is added to it or taken out, so an app folder
    /// made in 2024 whose files changed today would otherwise look untouched.
    /// None when nothing inside has a time (an empty folder).
    pub newest: Option<i64>,
}

/// When a file or folder was last modified, in milliseconds since 1970.
pub fn modified_ms(md: &fs::Metadata) -> Option<i64> {
    let since = md.modified().ok()?.duration_since(SystemTime::UNIX_EPOCH).ok()?;
    i64::try_from(since.as_millis()).ok()
}

pub fn dir_size(path: &Path, cancel: &AtomicBool) -> Measure {
    let entries = match fs::read_dir(path) {
        Ok(entries) => entries,
        Err(error) => return Measure { bytes: 0, denied: error.kind() == ErrorKind::PermissionDenied, newest: None },
    };
    let mut bytes = 0;
    let mut newest = None;
    let mut folders = Vec::new();
    for entry in entries.flatten() {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let Ok(md) = entry.metadata() else { continue };
        if is_link(&md) {
            continue;
        }
        newest = newest.max(modified_ms(&md));
        if md.is_dir() {
            folders.push(entry.path());
        } else {
            bytes += file_bytes(&md);
        }
    }
    let (inner, inner_newest) = folders
        .par_iter()
        .map(|folder| {
            let measure = dir_size(folder, cancel);
            (measure.bytes, measure.newest)
        })
        .reduce(|| (0, None), |a, b| (a.0 + b.0, a.1.max(b.1)));
    Measure { bytes: bytes + inner, denied: false, newest: newest.max(inner_newest) }
}

/// A scan running on its own threads. The screen reads it whenever `version` moves.
#[derive(Clone)]
pub struct ScanHandle {
    shared: Arc<Mutex<ScanSnapshot>>,
    version: Arc<AtomicU64>,
    cancel: Arc<AtomicBool>,
}

impl ScanHandle {
    pub fn new() -> ScanHandle {
        ScanHandle {
            shared: Arc::new(Mutex::new(ScanSnapshot::default())),
            version: Arc::new(AtomicU64::new(1)),
            cancel: Arc::new(AtomicBool::new(false)),
        }
    }

    /// Bumped every time the snapshot changes.
    pub fn version(&self) -> u64 {
        self.version.load(Ordering::Acquire)
    }

    /// A copy of the scan so far, items sorted largest first.
    pub fn snapshot(&self) -> ScanSnapshot {
        let mut snap = self.shared.lock().map(|s| s.clone()).unwrap_or_default();
        snap.sort();
        snap
    }

    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }

    pub fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    pub fn update(&self, change: impl FnOnce(&mut ScanSnapshot)) {
        if let Ok(mut snap) = self.shared.lock() {
            change(&mut snap);
        }
        self.version.fetch_add(1, Ordering::Release);
    }

    pub fn is_done(&self) -> bool {
        self.shared.lock().map(|s| s.phase == Phase::Done).unwrap_or(true)
    }

    /// Waits for the scan to finish and returns it.
    pub fn wait(&self) -> ScanSnapshot {
        while !self.is_done() && !self.cancelled() {
            std::thread::sleep(std::time::Duration::from_millis(30));
        }
        self.snapshot()
    }
}

impl Default for ScanHandle {
    fn default() -> Self {
        Self::new()
    }
}

struct Unit {
    path: PathBuf,
    category: CategoryId,
}

/// Starts measuring a drive on background threads.
pub fn start_scan(layout: &Layout) -> ScanHandle {
    let handle = ScanHandle::new();
    let layout = layout.clone();
    let worker = handle.clone();
    std::thread::spawn(move || run(&layout, &worker));
    handle
}

fn run(layout: &Layout, handle: &ScanHandle) {
    let started = Instant::now();
    let space = disk_space(&layout.drive);
    let past = if layout.remembers_scans() { history::last_scan(layout.drive.letter) } else { None };
    handle.update(|s| {
        s.space = space;
        s.past = past;
    });

    let mut units = Vec::new();
    let mut roots = layout.roots.clone();
    roots.sort_by_key(|r| r.category.index());
    for root in &roots {
        if handle.cancelled() {
            return;
        }
        let current = root.path.to_string_lossy().into_owned();
        handle.update(|s| s.current = current);
        expand(layout, handle, &root.path, root.category, root.hidden, &mut units);
    }

    units.par_iter().for_each(|unit| {
        if handle.cancelled() {
            return;
        }
        let measure = dir_size(&unit.path, &handle.cancel);
        if handle.cancelled() {
            return;
        }
        crate::browse::remember_newest(&unit.path, measure.newest);
        let current = unit.path.to_string_lossy().into_owned();
        handle.update(|s| {
            s.current = current;
            s.add(unit.category, measure.bytes);
            if measure.bytes > 0 {
                s.items[unit.category.index()].push(Item { path: unit.path.clone(), size: measure.bytes, dir: true });
            }
            if measure.denied && measure.bytes < 1_000_000 && unit.category != CategoryId::System {
                s.blocked.push(unit.path.clone());
            }
        });
    });
    if handle.cancelled() {
        return;
    }

    // Whatever the drive reports as used beyond what was measured belongs to
    // Windows: the system itself, restore points, and folders this account
    // may not read.
    let after = disk_space(&layout.drive);
    let mut measured = 0;
    handle.update(|s| {
        if after.total > 0 {
            s.space = after;
        }
        measured = s.measured;
        let rest = s.unmeasured();
        s.sizes[CategoryId::System.index()] += rest;
        s.current.clear();
        s.phase = Phase::Done;
    });
    if layout.remembers_scans() {
        history::remember_scan(layout.drive.letter, PastScan { seconds: started.elapsed().as_secs_f64(), bytes: measured });
    }
}

/// Lists a folder: loose files are counted at once, each subfolder is queued
/// to be measured. Subfolders that hold another root are opened instead, so
/// the inner root is not counted twice.
fn expand(layout: &Layout, handle: &ScanHandle, path: &Path, category: CategoryId, hidden: Option<CategoryId>, units: &mut Vec<Unit>) {
    let parent = key(path);
    let entries = match fs::read_dir(path) {
        Ok(entries) => entries,
        Err(error) => {
            if error.kind() == ErrorKind::PermissionDenied && category != CategoryId::System {
                handle.update(|s| s.blocked.push(path.to_path_buf()));
            }
            return;
        }
    };
    let mut files = Vec::new();
    for entry in entries.flatten() {
        if handle.cancelled() {
            return;
        }
        let child = entry.path();
        let child_key = key(&child);
        if layout.is_root(&child_key) || layout.skip(&child_key) {
            continue;
        }
        let Ok(md) = entry.metadata() else { continue };
        if is_link(&md) {
            continue;
        }
        let Some(kind) = layout.place(&parent, &name(&child), category, hidden) else { continue };
        if md.is_dir() {
            if layout.holds_root(&child_key) {
                expand(layout, handle, &child, kind, None, units);
            } else {
                units.push(Unit { path: child, category: kind });
            }
        } else {
            let bytes = file_bytes(&md);
            if bytes > 0 {
                files.push((kind, Item { path: child, size: bytes, dir: false }));
            }
        }
    }
    if !files.is_empty() {
        handle.update(|s| {
            for (kind, item) in files {
                s.add(kind, item.size);
                s.items[kind.index()].push(item);
            }
        });
    }
}

/// Measures one category again, after something was removed from it.
pub fn measure(category: CategoryId, layout: &Layout) -> u64 {
    let cancel = AtomicBool::new(false);
    layout.roots_of(category).map(|root| dir_size(&root.path, &cancel).bytes).sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn measures_a_folder() {
        let dir = std::env::temp_dir().join(format!("spacehound-test-{}", std::process::id()));
        fs::create_dir_all(dir.join("a").join("b")).unwrap();
        fs::write(dir.join("one.bin"), vec![0u8; 1000]).unwrap();
        fs::write(dir.join("a").join("b").join("two.bin"), vec![0u8; 3000]).unwrap();
        let measure = dir_size(&dir, &AtomicBool::new(false));
        assert_eq!(measure.bytes, 4000);
        assert!(!measure.denied);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn finds_the_newest_change_deep_inside() {
        use crate::test_util::{set_age, temp_folder};
        let dir = temp_folder("newest");
        let deep = dir.join("Apps").join("7.1");
        fs::create_dir_all(&deep).unwrap();
        set_age(&dir.join("old.txt"), 800);
        let fresh = set_age(&deep.join("fresh.dat"), 2);
        set_age(&deep, 700);
        set_age(&dir.join("Apps"), 700);
        set_age(&dir, 750);
        assert_eq!(dir_size(&dir, &AtomicBool::new(false)).newest, Some(fresh));

        // A folder's own time counts inside its parent: something was added to it or taken out.
        let moved = set_age(&deep, 1);
        assert_eq!(dir_size(&dir, &AtomicBool::new(false)).newest, Some(moved));

        // An empty folder has nothing inside to date.
        let empty = dir.join("empty");
        fs::create_dir_all(&empty).unwrap();
        assert_eq!(dir_size(&empty, &AtomicBool::new(false)).newest, None);
        fs::remove_dir_all(&dir).unwrap();
    }
}
