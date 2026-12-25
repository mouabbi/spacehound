//! What changed on a drive since an earlier scan: "12.4 GB more used than 3
//! weeks ago · Developer +8.1 GB, Documents +4.0 GB".
//!
//! Comparing with the scan just before would say nothing to someone who scans
//! twice in ten minutes, so the scan compared with is the newest that is at
//! least a day old. Two are kept per volume, in
//! %LOCALAPPDATA%\spacehound\before-<serial>.json: that one, and a newer one
//! that takes its place once it is a day old itself. Errors are ignored:
//! nothing is said then, and nothing is ever removed on the strength of this.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use crate::categories::CategoryId;
use crate::classify::ago;
use crate::drives::Drive;
use crate::format::size;
use crate::paths::key;
use crate::saved::{self, FORMAT, SavedScan};
use crate::scan::{Item, ScanSnapshot};
use crate::t;

const DAY: i64 = 24 * 3600 * 1000;
/// A change of the drive or a category smaller than this is everyday noise.
const NOTICE: u64 = 500_000_000;
/// The same for one item.
const NOTICE_ITEM: u64 = 100_000_000;
/// Categories named at most.
const NAMED: usize = 3;

/// What changed on the whole drive since an earlier scan.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Growth {
    /// When the earlier scan finished, in milliseconds since 1970.
    pub since: i64,
    /// Bytes used now beyond those used then; negative when fewer are.
    pub used: i64,
    /// The categories that changed the most in the same direction, most
    /// first. Empty when the two scans could not read the same folders: what
    /// one of them measured would then be System data to the other.
    pub categories: Vec<(CategoryId, i64)>,
}

impl Growth {
    /// What changed since the scan this one is compared with. None when
    /// there is none, or a size is not known.
    pub fn of(scan: &ScanSnapshot) -> Option<Growth> {
        let before = scan.before.as_deref()?;
        if scan.space.used == 0 || before.space.used == 0 {
            return None;
        }
        let used = change(before.space.used, scan.space.used);
        let mut categories: Vec<(CategoryId, i64)> = if used.unsigned_abs() >= NOTICE && read_the_same(scan, before) {
            CategoryId::ALL
                .into_iter()
                .map(|id| (id, change(before.sizes[id.index()], scan.size(id))))
                .filter(|(_, by)| by.unsigned_abs() >= NOTICE && by.signum() == used.signum())
                .collect()
        } else {
            Vec::new()
        };
        categories.sort_by_key(|(_, by)| std::cmp::Reverse(by.unsigned_abs()));
        categories.truncate(NAMED);
        Some(Growth { since: before.finished, used, categories })
    }

    /// "12.4 GB more used than 21 days ago", at `now`.
    pub fn short(&self, now: i64) -> String {
        let ago = ago(now - self.since);
        let by = size(self.used.unsigned_abs());
        if self.used.unsigned_abs() < NOTICE {
            t!("grew.same", ago = ago)
        } else if self.used > 0 {
            t!("grew.more", size = by, ago = ago)
        } else {
            t!("grew.less", size = by, ago = ago)
        }
    }

    /// [`Growth::short`], then "Developer +8.1 GB, Documents +4.0 GB".
    pub fn words(&self, now: i64) -> String {
        let short = self.short(now);
        if self.categories.is_empty() {
            return short;
        }
        let parts: Vec<String> = self.categories.iter().map(|(id, by)| format!("{} {}", id.name(), signed(*by))).collect();
        format!("{short} · {}", parts.join(", "))
    }
}

/// "2.1 GB more than 3 days ago", for an item of the scan's own lists that
/// the earlier scan listed too. An item only one of them lists is not called
/// new or grown: kept lists are cut short, so it may just not have been kept.
pub fn item_words(scan: &ScanSnapshot, item: &Item, now: i64) -> Option<String> {
    let before = scan.before.as_deref()?;
    let listed = before.items.iter().flatten().find(|i| i.path == item.path && i.dir == item.dir).map(|i| i.size);
    let then = listed.or_else(|| before.largest.iter().find(|f| !item.dir && f.path == item.path).map(|f| f.size))?;
    let by = change(then, item.size);
    let (amount, ago) = (size(by.unsigned_abs()), ago(now - before.finished));
    match by {
        _ if by.unsigned_abs() < NOTICE_ITEM => None,
        1.. => Some(t!("grew.item_more", size = amount, ago = ago)),
        _ => Some(t!("grew.item_less", size = amount, ago = ago)),
    }
}

fn change(then: u64, now: u64) -> i64 {
    i64::try_from(i128::from(now) - i128::from(then)).unwrap_or(0)
}

fn signed(by: i64) -> String {
    format!("{}{}", if by < 0 { "-" } else { "+" }, size(by.unsigned_abs()))
}

/// True when both scans were refused the same folders. As administrator, or
/// with a folder's rights changed, more is measured and less left to System data.
fn read_the_same(scan: &ScanSnapshot, before: &SavedScan) -> bool {
    let keys = |paths: &[PathBuf]| paths.iter().map(|p| key(p)).collect::<HashSet<_>>();
    keys(&scan.blocked) == keys(&before.blocked)
}

/// Where a drive's earlier scans are kept, beside its last one.
fn file_for(drive: &Drive) -> Option<PathBuf> {
    let last = saved::file_for(drive)?;
    let name = last.file_name()?.to_str()?.replacen("scan-", "before-", 1);
    Some(last.with_file_name(name))
}

/// The scan to compare a scan that just finished with. Call it before the
/// drive's last scan is replaced: the first time, that one is all there is.
pub fn compare_with(drive: &Drive, finished: &SavedScan) -> Option<SavedScan> {
    let file = file_for(drive)?;
    compare_in(&file, finished, || saved::load(drive))
}

/// [`compare_with`] with a given file. `last` reads the drive's last scan.
fn compare_in(file: &Path, finished: &SavedScan, last: impl FnOnce() -> Option<SavedScan>) -> Option<SavedScan> {
    let mut kept = read(file);
    if kept.is_empty() {
        kept.extend(last());
    }
    // Its paths would start with another letter, or the clock was set back.
    kept.retain(|s| s.format == FORMAT && s.letter == finished.letter && s.finished < finished.finished);
    kept.sort_by_key(|s| s.finished);
    let old = |s: &SavedScan| finished.finished - s.finished >= DAY;
    let before = kept.iter().rposition(old).map(|at| kept.swap_remove(at));
    // The newer one waits to be a day old; without one, this scan starts waiting.
    let waiting = kept.into_iter().filter(|s| !old(s)).max_by_key(|s| s.finished).unwrap_or_else(|| finished.clone());
    write(file, before.iter().cloned().chain([waiting]).map(light).collect());
    before
}

/// Without what is not compared.
fn light(mut scan: SavedScan) -> SavedScan {
    scan.developer.clear();
    scan.culprits.clear();
    scan
}

fn read(file: &Path) -> Vec<SavedScan> {
    std::fs::read(file).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default()
}

/// Written beside the file, then moved over it, so a crash never leaves half of it.
fn write(file: &Path, scans: Vec<SavedScan>) {
    let Ok(text) = serde_json::to_vec(&scans) else { return };
    if let Some(folder) = file.parent() {
        let _ = std::fs::create_dir_all(folder);
    }
    let partial = file.with_extension("json.tmp");
    if std::fs::write(&partial, text).is_err() || std::fs::rename(&partial, file).is_err() {
        let _ = std::fs::remove_file(&partial);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::categories::CategoryId::{Caches, Developer, Documents, System, Videos};
    use crate::drives::Space;
    use crate::scan::Phase;
    use crate::test_util::temp_folder;

    const GB: u64 = 1_000_000_000;

    fn scan(used: u64, sizes: &[(CategoryId, u64)]) -> ScanSnapshot {
        let mut scan = ScanSnapshot { phase: Phase::Done, ..ScanSnapshot::default() };
        scan.space = Space { total: 512 * GB, used: used * GB, available: (512 - used) * GB };
        for (id, gb) in sizes {
            scan.sizes[id.index()] = gb * GB;
        }
        scan
    }

    fn since(mut now: ScanSnapshot, then: &ScanSnapshot) -> ScanSnapshot {
        now.before = Some(Arc::new(SavedScan::new(then, 'C', 1_000)));
        now
    }

    #[test]
    fn says_what_grew_most_first() {
        let then = scan(400, &[(Developer, 20), (Documents, 50), (Videos, 30), (Caches, 9), (System, 60)]);
        let now = since(scan(412, &[(Developer, 28), (Documents, 54), (Videos, 31), (Caches, 5), (System, 63)]), &then);
        let growth = Growth::of(&now).unwrap();
        assert_eq!(growth.categories, [(Developer, 8 * GB as i64), (Documents, 4 * GB as i64), (System, 3 * GB as i64)]);
        let at = 1_000 + 3 * DAY;
        assert_eq!(growth.short(at), "12.0 GB more used than 3 days ago");
        assert_eq!(growth.words(at), "12.0 GB more used than 3 days ago · Developer +8.0 GB, Documents +4.0 GB, System data +3.0 GB");
        // Less used: what shrank.
        let freed =
            Growth::of(&since(scan(396, &[(Developer, 20), (Documents, 50), (Videos, 30), (Caches, 5), (System, 60)]), &then)).unwrap();
        assert_eq!(freed.words(at), "4.0 GB less used than 3 days ago · Caches -4.0 GB");
        let same = Growth::of(&since(then.clone(), &then)).unwrap();
        assert_eq!(same.words(at), "about as much used as 3 days ago");
        assert_eq!(Growth::of(&then), None, "nothing to compare with");
    }

    #[test]
    fn names_no_category_when_the_scans_read_different_folders() {
        let mut then = scan(400, &[(Documents, 50), (System, 60)]);
        then.blocked = vec![PathBuf::from(r"C:\Users\guest")];
        // As administrator: the guest's 10 GB moved from System data to Documents.
        let now = since(scan(402, &[(Documents, 62), (System, 50)]), &then);
        let growth = Growth::of(&now).unwrap();
        assert_eq!((growth.used, growth.categories.len()), (2 * GB as i64, 0));
        // The same folders in another case are the same.
        let mut now = scan(402, &[(Documents, 52), (System, 60)]);
        now.blocked = vec![PathBuf::from(r"C:\USERS\guest")];
        assert_eq!(Growth::of(&since(now, &then)).unwrap().categories, [(Documents, 2 * GB as i64)]);
    }

    #[test]
    fn an_item_only_one_scan_lists_is_not_called_grown() {
        let item = |path: &str, gb: u64| Item { path: PathBuf::from(path), size: gb * GB, dir: true };
        let mut then = scan(400, &[]);
        then.items[Documents.index()] = vec![item(r"C:\a", 2), item(r"C:\b", 5), item(r"C:\c", 1)];
        let now = since(scan(400, &[]), &then);
        let words = |i: Item| item_words(&now, &i, 1_000 + 2 * DAY);
        assert_eq!(words(item(r"C:\a", 5)).as_deref(), Some("3.0 GB more than 2 days ago"));
        assert_eq!(words(item(r"C:\b", 1)).as_deref(), Some("4.0 GB less than 2 days ago"));
        assert_eq!(words(item(r"C:\c", 1)), None);
        assert_eq!(words(item(r"C:\new", 9)), None);
    }

    #[test]
    fn compares_with_the_newest_scan_at_least_a_day_old() {
        let base = temp_folder("growth");
        let file = base.join("spacehound").join("before-1.json");
        let at = |hours: i64| SavedScan::new(&scan(100, &[]), 'C', 1_000 + hours * DAY / 24);
        let step = |hours: i64| compare_in(&file, &at(hours), || None).map(|s| (s.finished - 1_000) / (DAY / 24));
        assert_eq!(step(0), None, "the first scan");
        assert_eq!(step(1), None, "an hour later");
        assert_eq!(step(23), None);
        // Scanning often never pushes the older scan out.
        assert_eq!(step(24), Some(0));
        assert_eq!(step(25), Some(0));
        assert_eq!(step(40), Some(0));
        // The scan of hour 24 is a day old now.
        assert_eq!(step(50), Some(24));
        assert_eq!(step(400), Some(50));
        assert_eq!(read(&file).len(), 2, "never more than two");
        // A clock set back, another letter, a broken file: nothing to compare with.
        assert_eq!(step(-100), None);
        let other = SavedScan::new(&scan(100, &[]), 'D', 1_000 + 900 * DAY);
        assert!(compare_in(&file, &other, || None).is_none());
        std::fs::write(&file, "[{ half").unwrap();
        assert_eq!(step(500), None);
        assert_eq!(step(600), Some(500), "and starts again");
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn starts_from_the_last_scan_of_the_version_before() {
        let base = temp_folder("growth-first");
        let file = base.join("before-1.json");
        let last = SavedScan::new(&scan(100, &[]), 'C', 1_000);
        let now = SavedScan::new(&scan(110, &[]), 'C', 1_000 + 20 * DAY);
        assert_eq!(compare_in(&file, &now, || Some(last)).map(|s| s.finished), Some(1_000));
        std::fs::remove_dir_all(&base).unwrap();
    }
}
