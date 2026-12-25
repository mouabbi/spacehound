//! The last finished scan of each drive, kept so the apps can open with it at
//! once ("results from 2 hours ago · refreshing") while a fresh scan runs: a
//! full scan takes seconds to a minute, reading the saved one milliseconds.
//! Kept per volume in %LOCALAPPDATA%\spacehound\scan-<serial>.json, by the
//! serial Windows gave the volume, so a USB drive that comes back under
//! another letter is not shown another drive's results. A file that cannot
//! be read, or that another version of the format wrote, is deleted and
//! ignored: the next finished scan writes a new one.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::browse::Culprit;
use crate::categories::PerCategory;
use crate::classify;
use crate::developer::DevFolder;
use crate::drives::{Drive, Space};
use crate::scan::{Item, LargeFile, Phase, ScanSnapshot};
use crate::{t, tn};

/// The version of the file. Bump it whenever what is saved changes meaning:
/// an older file is then deleted rather than misread.
pub const FORMAT: u32 = 1;

/// Items kept per category: as many as the apps list.
pub const KEPT_ITEMS: usize = 150;
/// The most unreadable folders and project folders a saved scan keeps
/// (largest project folders first), so the file stays small on any PC.
pub const KEPT_EXTRAS: usize = 500;

/// A finished scan as it is kept between runs.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SavedScan {
    /// [`FORMAT`] when it was written.
    pub format: u32,
    /// The drive's letter then. Paths in here start with it, so a drive that
    /// now has another letter is scanned afresh instead.
    pub letter: char,
    /// When the scan finished, in milliseconds since 1970.
    pub finished: i64,
    pub space: Space,
    pub measured: u64,
    /// Bytes per category, unmeasured space already in System data.
    pub sizes: PerCategory<u64>,
    /// The largest items per category, at most [`KEPT_ITEMS`], largest first.
    pub items: PerCategory<Vec<Item>>,
    /// Folders this account may not read, at most [`KEPT_EXTRAS`].
    pub blocked: Vec<PathBuf>,
    /// Project folders that rebuild, the largest [`KEPT_EXTRAS`], largest first.
    pub developer: Vec<DevFolder>,
    /// The largest files of the drive, at most [`KEPT_ITEMS`]. Not in files
    /// from before 0.2, which are read all the same.
    #[serde(default)]
    pub largest: Vec<LargeFile>,
    /// Where the space is in folders the apps looked into after the scan.
    /// See [`remember_culprit`].
    pub culprits: Vec<(PathBuf, Culprit)>,
}

impl SavedScan {
    /// What to keep of a finished scan that ended at `finished`. Paths that
    /// are not valid Unicode (Windows allows them; JSON cannot hold them) are
    /// left out of the lists; their bytes still count in the sizes.
    pub fn new(scan: &ScanSnapshot, letter: char, finished: i64) -> SavedScan {
        let items = std::array::from_fn(|i| {
            let mut list: Vec<Item> = scan.items[i].iter().filter(|item| unicode(&item.path)).cloned().collect();
            list.sort_by_key(|item| std::cmp::Reverse(item.size));
            list.truncate(KEPT_ITEMS);
            list
        });
        SavedScan {
            format: FORMAT,
            letter: letter.to_ascii_uppercase(),
            finished,
            space: scan.space,
            measured: scan.measured,
            sizes: scan.sizes,
            items,
            blocked: scan.blocked.iter().filter(|path| unicode(path)).take(KEPT_EXTRAS).cloned().collect(),
            developer: {
                let mut folders: Vec<DevFolder> = scan.developer.iter().filter(|folder| unicode(&folder.path)).cloned().collect();
                folders.sort_by_key(|folder| std::cmp::Reverse(folder.size));
                folders.truncate(KEPT_EXTRAS);
                folders
            },
            largest: scan.largest.iter().filter(|file| unicode(&file.path)).take(KEPT_ITEMS).cloned().collect(),
            culprits: Vec::new(),
        }
    }

    /// The saved scan as a finished one, for the screens to draw the same
    /// way as a fresh scan.
    pub fn snapshot(&self) -> ScanSnapshot {
        ScanSnapshot {
            phase: Phase::Done,
            space: self.space,
            measured: self.measured,
            sizes: self.sizes,
            items: self.items.clone(),
            blocked: self.blocked.clone(),
            developer: self.developer.clone(),
            largest: self.largest.clone(),
            ..ScanSnapshot::default()
        }
    }

    /// Where the space is in `folder`, when an app found it after this scan.
    pub fn culprit(&self, folder: &Path) -> Option<&Culprit> {
        self.culprits.iter().find(|(path, _)| path == folder).map(|(_, culprit)| culprit)
    }

    /// "results from 2 hours ago", at `now` (milliseconds since 1970).
    pub fn age_words(&self, now: i64) -> String {
        let ms = now.saturating_sub(self.finished);
        if ms < MINUTE { t!("saved.just_now").into() } else { t!("saved.from", ago = ago(ms)) }
    }

    /// "results from 2 hours ago · refreshing": what the apps say while they
    /// show this and a fresh scan runs.
    pub fn refreshing_words(&self, now: i64) -> String {
        t!("saved.refreshing", age = self.age_words(now))
    }
}

/// True when the path can be written as JSON text.
fn unicode(path: &Path) -> bool {
    path.to_str().is_some()
}

const MINUTE: i64 = 60_000;
const HOUR: i64 = 60 * MINUTE;

/// "a moment ago", "5 minutes ago", "2 hours ago", "3 days ago".
fn ago(ms: i64) -> String {
    match ms.max(0) {
        ms if ms < MINUTE => t!("time.moment").into(),
        ms if ms < HOUR => tn!("time.minutes_ago", ms / MINUTE),
        ms if ms < 24 * HOUR => tn!("time.hours_ago", ms / HOUR),
        ms => classify::ago(ms),
    }
}

/// Now, in milliseconds since 1970.
pub fn now_ms() -> i64 {
    classify::now_ms()
}

/// Where the drive's last scan is kept, or None when Windows names no
/// AppData\Local or the volume has no serial to tell it by.
pub fn file_for(drive: &Drive) -> Option<PathBuf> {
    let local = std::env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty())?;
    let serial = crate::sys::volume_serial(&drive.root_text())?;
    Some(PathBuf::from(local).join("spacehound").join(format!("scan-{serial:08X}.json")))
}

/// The drive's last finished scan, when one was kept and can still be read.
/// For real drives only: the demo's drives have real letters.
pub fn load(drive: &Drive) -> Option<SavedScan> {
    load_from(&file_for(drive)?, drive.letter)
}

/// Keeps a finished scan of the drive, in place of the one before.
pub fn save(drive: &Drive, scan: &SavedScan) {
    if let Some(file) = file_for(drive) {
        save_to(&file, scan);
    }
}

/// Adds where the space is in `folder`, found after the drive's last scan,
/// to that scan, so the next start shows it at once too. Nothing happens
/// when no scan of the drive is kept: culprits belong with the scan they
/// were found after, and the next scan starts without any.
pub fn remember_culprit(drive: &Drive, folder: &Path, culprit: &Culprit) {
    if let Some(file) = file_for(drive) {
        remember_culprit_in(&file, drive.letter, folder, culprit);
    }
}

/// [`load`] from a given file. Deletes the file when it holds no scan of
/// this drive in this format.
pub fn load_from(file: &Path, letter: char) -> Option<SavedScan> {
    let bytes = match std::fs::read(file) {
        Ok(bytes) => bytes,
        // Missing, or busy being replaced: nothing to show, nothing to delete.
        Err(_) => return None,
    };
    let scan = serde_json::from_slice::<SavedScan>(&bytes).ok().filter(|s| s.format == FORMAT && s.letter == letter.to_ascii_uppercase());
    if scan.is_none() {
        let _ = std::fs::remove_file(file);
    }
    scan
}

/// [`save`] to a given file. Written beside it, then moved over it, so a
/// crash never leaves half a file. Errors are ignored: this only ever makes
/// the next start quicker.
pub fn save_to(file: &Path, scan: &SavedScan) {
    let Ok(text) = serde_json::to_vec(scan) else { return };
    if let Some(folder) = file.parent() {
        let _ = std::fs::create_dir_all(folder);
    }
    let partial = file.with_extension("json.tmp");
    if std::fs::write(&partial, text).is_err() || std::fs::rename(&partial, file).is_err() {
        let _ = std::fs::remove_file(&partial);
    }
}

/// [`remember_culprit`] in a given file.
pub fn remember_culprit_in(file: &Path, letter: char, folder: &Path, culprit: &Culprit) {
    if !unicode(folder) {
        return;
    }
    let Some(mut scan) = load_from(file, letter) else { return };
    let keep = |items: &[Item]| items.iter().filter(|item| unicode(&item.path)).cloned().collect();
    let culprit = Culprit { chain: keep(&culprit.chain), top: keep(&culprit.top) };
    scan.culprits.retain(|(path, _)| path != folder);
    scan.culprits.push((folder.to_path_buf(), culprit));
    save_to(file, &scan);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::categories::CategoryId;
    use crate::developer::DevKind;
    use crate::test_util::temp_folder;

    const HOUR: i64 = 3_600_000;

    fn item(path: &str, size: u64) -> Item {
        Item { path: PathBuf::from(path), size, dir: true }
    }

    fn finished_scan() -> ScanSnapshot {
        let mut scan = ScanSnapshot { phase: Phase::Done, measured: 9_300, ..ScanSnapshot::default() };
        scan.space = Space { total: 512_000_000_000, available: 15_500_000_000, used: 496_500_000_000 };
        scan.sizes[CategoryId::Caches.index()] = 7_300;
        scan.sizes[CategoryId::Apps.index()] = 2_000;
        scan.items[CategoryId::Caches.index()] = vec![item("C:\\Temp\\WinGet", 300), item("C:\\CapCut\\Cache", 7_000)];
        scan.items[CategoryId::Apps.index()] = (0..400).map(|i| item(&format!("C:\\Apps\\{i}"), i)).collect();
        scan.blocked = vec![PathBuf::from("C:\\ProgramData\\Packages")];
        scan.developer =
            vec![DevFolder { path: PathBuf::from("C:\\code\\web\\node_modules"), size: 900, newest: Some(5), kind: DevKind::NodeModules }];
        scan
    }

    #[test]
    fn keeps_the_saved_lists_short() {
        use crate::developer::{DevFolder, DevKind};
        let scan = ScanSnapshot {
            phase: Phase::Done,
            blocked: (0..2_000).map(|i| PathBuf::from(format!("C:\\locked\\{i}"))).collect(),
            developer: (0..2_000u64)
                .map(|i| DevFolder {
                    path: PathBuf::from(format!("C:\\p{i}\\node_modules")),
                    size: i,
                    newest: None,
                    kind: DevKind::NodeModules,
                })
                .collect(),
            ..ScanSnapshot::default()
        };
        let saved = SavedScan::new(&scan, 'C', 0);
        assert_eq!(saved.blocked.len(), KEPT_EXTRAS);
        assert_eq!(saved.developer.len(), KEPT_EXTRAS);
        assert_eq!(saved.developer[0].size, 1_999, "the largest project folders are the ones kept");
        assert!(serde_json::to_vec(&saved).unwrap().len() < 200_000);
    }

    #[test]
    fn keeps_a_finished_scan_and_shows_it_as_one() {
        let base = temp_folder("saved");
        let file = base.join("spacehound").join("scan-1A2B3C4D.json");
        assert_eq!(load_from(&file, 'C'), None);
        let scan = finished_scan();
        let saved = SavedScan::new(&scan, 'c', 1_000);
        // The largest items, as many as the apps list, largest first.
        let apps = &saved.items[CategoryId::Apps.index()];
        assert_eq!(apps.len(), KEPT_ITEMS);
        assert_eq!((apps[0].size, apps[KEPT_ITEMS - 1].size), (399, 250));
        assert_eq!(saved.items[CategoryId::Caches.index()][0].size, 7_000);
        save_to(&file, &saved);
        let back = load_from(&file, 'C').unwrap();
        assert_eq!(back, saved);
        let shown = back.snapshot();
        assert_eq!(shown.phase, Phase::Done);
        assert_eq!((shown.space, shown.measured, shown.sizes), (scan.space, scan.measured, scan.sizes));
        assert_eq!((&shown.blocked, &shown.developer), (&scan.blocked, &scan.developer));
        assert_eq!(shown.items(CategoryId::Caches), &saved.items[CategoryId::Caches.index()][..]);
        // A newer scan takes its place.
        save_to(&file, &SavedScan::new(&scan, 'C', 2_000));
        assert_eq!(load_from(&file, 'C').map(|s| s.finished), Some(2_000));
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn leaves_out_names_that_are_not_unicode() {
        use std::os::windows::ffi::OsStringExt;
        let base = temp_folder("saved-odd");
        let file = base.join("scan-1A2B3C4D.json");
        // A deleted file's name in the Recycle Bin, with a lone surrogate.
        let odd = PathBuf::from("C:\\$Recycle.Bin\\S-1-5-21-1").join(std::ffi::OsString::from_wide(&[b'$' as u16, 0xD800]));
        let odd_item = Item { path: odd.clone(), size: 5_000, dir: false };
        let mut scan = finished_scan();
        scan.items[CategoryId::Trash.index()] = vec![odd_item.clone(), item("C:\\$Recycle.Bin\\x", 10)];
        scan.sizes[CategoryId::Trash.index()] = 5_010;
        scan.blocked.push(odd.clone());
        save_to(&file, &SavedScan::new(&scan, 'C', 1_000));
        let saved = load_from(&file, 'C').unwrap();
        assert_eq!(saved.items[CategoryId::Trash.index()], vec![item("C:\\$Recycle.Bin\\x", 10)]);
        assert_eq!(saved.sizes[CategoryId::Trash.index()], 5_010, "still counted");
        assert_eq!(saved.blocked, vec![PathBuf::from("C:\\ProgramData\\Packages")]);
        // Nor in a culprit.
        let culprit = Culprit { chain: vec![odd_item], top: vec![item("C:\\a", 1)] };
        remember_culprit_in(&file, 'C', Path::new("C:\\$Recycle.Bin"), &culprit);
        remember_culprit_in(&file, 'C', &odd, &culprit);
        let saved = load_from(&file, 'C').unwrap();
        let bin = PathBuf::from("C:\\$Recycle.Bin");
        assert_eq!(saved.culprits, vec![(bin, Culprit { chain: vec![], top: vec![item("C:\\a", 1)] })]);
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn deletes_a_file_it_cannot_use() {
        let base = temp_folder("saved-bad");
        let file = base.join("scan-1A2B3C4D.json");
        // Not JSON.
        std::fs::write(&file, b"{not json").unwrap();
        assert_eq!(load_from(&file, 'C'), None);
        assert!(!file.exists());
        // Another version of the format.
        let mut old = SavedScan::new(&finished_scan(), 'C', 1_000);
        old.format = FORMAT + 1;
        save_to(&file, &old);
        assert_eq!(load_from(&file, 'C'), None);
        assert!(!file.exists());
        // The drive has another letter now: its paths would point elsewhere.
        save_to(&file, &SavedScan::new(&finished_scan(), 'E', 1_000));
        assert_eq!(load_from(&file, 'F'), None);
        assert!(!file.exists());
        // Some other shape of JSON.
        std::fs::write(&file, br#"{"format": 1, "letter": "C"}"#).unwrap();
        assert_eq!(load_from(&file, 'C'), None);
        assert!(!file.exists());
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn reads_what_the_version_before_wrote() {
        let base = temp_folder("saved-01");
        let file = base.join("scan-1A2B3C4D.json");
        let saved = SavedScan::new(&finished_scan(), 'C', 1_000);
        let mut value = serde_json::to_value(&saved).unwrap();
        // 0.1 knew nothing of the largest files.
        assert!(value.as_object_mut().unwrap().remove("largest").is_some());
        std::fs::write(&file, serde_json::to_vec(&value).unwrap()).unwrap();
        let read = load_from(&file, 'C').expect("still read, not deleted");
        assert_eq!((read.sizes, read.largest.len()), (saved.sizes, 0));
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn remembers_culprits_found_after_the_scan() {
        let base = temp_folder("saved-culprits");
        let file = base.join("scan-1A2B3C4D.json");
        let capcut = PathBuf::from("C:\\CapCut");
        let culprit = Culprit { chain: vec![item("C:\\CapCut\\Cache", 7_000)], top: vec![] };
        // No scan kept: nothing to add to.
        remember_culprit_in(&file, 'C', &capcut, &culprit);
        assert!(!file.exists());
        save_to(&file, &SavedScan::new(&finished_scan(), 'C', 1_000));
        remember_culprit_in(&file, 'C', &capcut, &Culprit::default());
        remember_culprit_in(&file, 'C', &capcut, &culprit);
        let saved = load_from(&file, 'C').unwrap();
        assert_eq!(saved.culprits.len(), 1, "found again, kept once");
        assert_eq!(saved.culprit(&capcut), Some(&culprit));
        assert_eq!(saved.culprit(Path::new("C:\\Other")), None);
        // The next scan starts without them.
        save_to(&file, &SavedScan::new(&finished_scan(), 'C', 2_000));
        assert!(load_from(&file, 'C').unwrap().culprits.is_empty());
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn says_how_old_the_results_are() {
        let saved = SavedScan::new(&finished_scan(), 'C', 10 * 24 * HOUR);
        let at = |later: i64| saved.age_words(saved.finished + later);
        assert_eq!(at(20_000), "results from a moment ago");
        assert_eq!(at(-5_000), "results from a moment ago", "a clock set back");
        assert_eq!(at(60_000), "results from 1 minute ago");
        assert_eq!(at(59 * 60_000), "results from 59 minutes ago");
        assert_eq!(at(HOUR), "results from 1 hour ago");
        assert_eq!(at(2 * HOUR + 59 * 60_000), "results from 2 hours ago");
        assert_eq!(at(24 * HOUR), "results from 1 day ago");
        assert_eq!(at(3 * 24 * HOUR), "results from 3 days ago");
        assert_eq!(saved.refreshing_words(saved.finished + 2 * HOUR), "results from 2 hours ago · refreshing");
    }

    #[cfg(windows)]
    #[test]
    fn keeps_each_volume_in_its_own_file() {
        let Some(drive) = crate::drives::list_drives().into_iter().next() else { return };
        let file = file_for(&drive).unwrap();
        let name = file.file_name().unwrap().to_string_lossy().into_owned();
        assert!(name.starts_with("scan-") && name.ends_with(".json") && name.len() == "scan-12345678.json".len(), "{name}");
        assert!(file.parent().unwrap().ends_with("spacehound"));
    }
}
