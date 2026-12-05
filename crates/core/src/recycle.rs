//! The Recycle Bin. Each drive keeps one folder per account in `$Recycle.Bin`,
//! named after the account's SID. Inside, every deleted thing is a pair: `$Rxxxxxx`
//! holds the data and `$Ixxxxxx` records where it came from.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

/// This account's SID, e.g. "S-1-5-21-…-1001".
fn user_sid() -> Option<&'static str> {
    static SID: OnceLock<Option<String>> = OnceLock::new();
    SID.get_or_init(|| {
        let mut command = std::process::Command::new("whoami");
        command.args(["/user", "/fo", "csv", "/nh"]);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            command.creation_flags(CREATE_NO_WINDOW);
        }
        let output = command.output().ok()?;
        let text = String::from_utf8_lossy(&output.stdout);
        text.split(',').map(|field| field.trim().trim_matches('"').to_string()).find(|field| field.starts_with("S-1-"))
    })
    .as_deref()
}

/// This account's Recycle Bin folder on a drive, when there is one.
pub fn bin_folder(drive_root: &Path) -> Option<PathBuf> {
    own_bin(drive_root, user_sid())
}

/// Only the folder named after this account's SID. Other accounts' folders
/// are never used, even when this account may read them (as administrator):
/// clearing them would delete someone else's files for good.
fn own_bin(drive_root: &Path, sid: Option<&str>) -> Option<PathBuf> {
    let own = drive_root.join("$Recycle.Bin").join(sid?);
    fs::read_dir(&own).is_ok().then_some(own)
}

/// The `$I` record that goes with a `$R` item.
pub fn info_path(item: &Path) -> Option<PathBuf> {
    let name = crate::paths::name(item);
    let rest = name.strip_prefix("$R").or_else(|| name.strip_prefix("$r"))?;
    Some(item.with_file_name(format!("$I{rest}")))
}

/// The `$I` record of an item, only when the item is a `$R` entry sitting
/// directly in the Recycle Bin folder `bin`. Things inside a deleted folder
/// keep their own names, even ones that look like `$R`.
pub fn record_of(item: &Path, bin: &Path) -> Option<PathBuf> {
    let parent = crate::paths::key(item.parent()?);
    if parent != crate::paths::key(bin) {
        return None;
    }
    info_path(item)
}

/// When an item was put in the Recycle Bin, as a FILETIME read from its `$I`
/// record (offset 16), or None when the record cannot be read.
pub fn deleted_at(item: &Path) -> Option<i64> {
    let bytes = fs::read(info_path(item)?).ok()?;
    Some(i64::from_le_bytes(bytes.get(16..24)?.try_into().ok()?))
}

/// Original paths already read, by `$R` path.
fn origins() -> &'static Mutex<HashMap<PathBuf, Option<PathBuf>>> {
    static CACHE: OnceLock<Mutex<HashMap<PathBuf, Option<PathBuf>>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Where a deleted item came from, read from its `$I` record once.
pub fn original_path(item: &Path) -> Option<PathBuf> {
    if let Some(found) = origins().lock().ok()?.get(item) {
        return found.clone();
    }
    read_original_path(item)
}

/// Where a deleted item came from, read from its `$I` record now. Windows
/// may give a new item the name of one deleted earlier, so a fresh read is
/// the only sure answer right after a move.
pub fn read_original_path(item: &Path) -> Option<PathBuf> {
    let found = info_path(item).and_then(|info| fs::read(info).ok()).and_then(|bytes| parse_info(&bytes));
    if let Ok(mut map) = origins().lock() {
        map.insert(item.to_path_buf(), found.clone());
    }
    found
}

/// Forgets what was read about an item that is gone from the Recycle Bin.
pub fn forget(item: &Path) {
    if let Ok(mut map) = origins().lock() {
        map.remove(item);
    }
}

/// Version 1 (Vista to 8.1): the path is a fixed 520-byte field at 24.
/// Version 2 (Windows 10 and 11): a character count at 24, then the path.
fn parse_info(bytes: &[u8]) -> Option<PathBuf> {
    let version = u64::from_le_bytes(bytes.get(0..8)?.try_into().ok()?);
    let utf16 = |raw: &[u8]| -> String {
        let units: Vec<u16> = raw.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).take_while(|&u| u != 0).collect();
        String::from_utf16_lossy(&units)
    };
    let text = match version {
        1 => utf16(bytes.get(24..24 + 520)?),
        2 => {
            let count = u32::from_le_bytes(bytes.get(24..28)?.try_into().ok()?) as usize;
            utf16(bytes.get(28..28 + count * 2)?)
        }
        _ => return None,
    };
    (!text.is_empty()).then(|| PathBuf::from(text))
}

/// The name to show for an item in the Recycle Bin: its original name.
pub fn display_name(item: &Path) -> String {
    original_path(item).map(|p| crate::paths::name(&p)).unwrap_or_else(|| crate::paths::name(item))
}

/// After something was moved to the Recycle Bin, finds the `$R` item it
/// became in the bin folder `bin`, so it can be listed right away. When
/// several came from the same place, the newest is the one just moved.
pub fn find_moved(original: &Path, bin: &Path) -> Option<PathBuf> {
    let target = crate::paths::key(original);
    fs::read_dir(bin)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| crate::paths::name(p).starts_with("$R"))
        // Read afresh: Windows may have reused the name of an item deleted earlier.
        .filter(|p| read_original_path(p).is_some_and(|o| crate::paths::key(&o) == target))
        .max_by_key(|p| moved_at(p))
}

/// When an item went into the Recycle Bin, as a FILETIME: from its `$I`
/// record, else from the item's own modification time.
fn moved_at(item: &Path) -> i64 {
    deleted_at(item).unwrap_or_else(|| {
        let modified = fs::symlink_metadata(item).and_then(|md| md.modified()).ok();
        let since_1970 = modified.and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).unwrap_or_default();
        // FILETIME counts 100-nanosecond steps from 1601.
        (since_1970.as_secs() as i64 + 11_644_473_600) * 10_000_000 + i64::from(since_1970.subsec_nanos() / 100)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A version 2 `$I` record for a file that came from `path`.
    fn record(path: &str) -> Vec<u8> {
        let units: Vec<u16> = path.encode_utf16().chain(std::iter::once(0)).collect();
        let mut bytes = Vec::new();
        bytes.extend(2u64.to_le_bytes());
        bytes.extend(1234u64.to_le_bytes());
        bytes.extend(0u64.to_le_bytes());
        bytes.extend((units.len() as u32).to_le_bytes());
        for u in units {
            bytes.extend(u.to_le_bytes());
        }
        bytes
    }

    #[test]
    fn reads_version_2_records() {
        let path = "C:\\Users\\Mo\\Downloads\\setup.exe";
        assert_eq!(parse_info(&record(path)), Some(PathBuf::from(path)));
    }

    #[test]
    fn rereads_a_reused_name() {
        let root = crate::test_util::temp_folder("reused");
        let item = root.join("$RAB.txt");
        fs::write(root.join("$IAB.txt"), record("C:\\old.txt")).unwrap();
        assert_eq!(original_path(&item), Some(PathBuf::from("C:\\old.txt")));
        // Windows gave the same name to something deleted later.
        fs::write(root.join("$IAB.txt"), record("C:\\new.txt")).unwrap();
        assert_eq!(read_original_path(&item), Some(PathBuf::from("C:\\new.txt")));
        assert_eq!(original_path(&item), Some(PathBuf::from("C:\\new.txt")));
        forget(&item);
        fs::write(root.join("$IAB.txt"), record("C:\\third.txt")).unwrap();
        assert_eq!(original_path(&item), Some(PathBuf::from("C:\\third.txt")));
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn uses_only_this_accounts_bin() {
        let root = std::env::temp_dir().join(format!("spacehound-bin-{}", std::process::id()));
        let bin = root.join("$Recycle.Bin");
        fs::create_dir_all(bin.join("S-1-5-21-other")).unwrap();
        // Another account's readable folder is never picked.
        assert_eq!(own_bin(&root, Some("S-1-5-21-me")), None);
        assert_eq!(own_bin(&root, None), None);
        fs::create_dir_all(bin.join("S-1-5-21-me")).unwrap();
        assert_eq!(own_bin(&root, Some("S-1-5-21-me")), Some(bin.join("S-1-5-21-me")));
        assert_eq!(own_bin(&root, None), None);
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn pairs_only_in_the_bin_folder() {
        let bin = Path::new("C:\\$Recycle.Bin\\S-1");
        assert_eq!(record_of(&bin.join("$RAB12CD.txt"), bin), Some(bin.join("$IAB12CD.txt")));
        assert_eq!(record_of(&bin.join("$RAB12CD").join("$RXY"), bin), None);
        assert_eq!(record_of(&bin.join("desktop.ini"), bin), None);
    }

    #[test]
    fn reads_the_deletion_time() {
        let root = std::env::temp_dir().join(format!("spacehound-deleted-{}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        let mut bytes = Vec::new();
        bytes.extend(2u64.to_le_bytes());
        bytes.extend(10u64.to_le_bytes());
        bytes.extend(133_000_000_000_000_000i64.to_le_bytes());
        fs::write(root.join("$IAB"), &bytes).unwrap();
        assert_eq!(deleted_at(&root.join("$RAB")), Some(133_000_000_000_000_000));
        assert_eq!(deleted_at(&root.join("$RCD")), None);
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn finds_the_newest_item_moved_from_a_path() {
        let bin = crate::test_util::temp_folder("moved");
        let at = |path: &str, time: i64| {
            let mut bytes = record(path);
            bytes[16..24].copy_from_slice(&time.to_le_bytes());
            bytes
        };
        fs::write(bin.join("$IAB.txt"), at("C:\\docs\\a.txt", 100)).unwrap();
        fs::write(bin.join("$RAB.txt"), b"old").unwrap();
        fs::write(bin.join("$ICD.txt"), at("C:\\docs\\a.txt", 200)).unwrap();
        fs::write(bin.join("$RCD.txt"), b"new").unwrap();
        fs::write(bin.join("$IEF.txt"), at("C:\\docs\\b.txt", 300)).unwrap();
        fs::write(bin.join("$REF.txt"), b"other").unwrap();
        assert_eq!(find_moved(Path::new("c:\\DOCS\\a.txt"), &bin), Some(bin.join("$RCD.txt")));
        assert_eq!(find_moved(Path::new("C:\\docs\\c.txt"), &bin), None);
        fs::remove_dir_all(&bin).unwrap();
    }

    #[test]
    fn pairs_r_with_i() {
        assert_eq!(info_path(Path::new("C:\\$Recycle.Bin\\S-1\\$RAB12CD.txt")), Some(PathBuf::from("C:\\$Recycle.Bin\\S-1\\$IAB12CD.txt")));
        assert_eq!(info_path(Path::new("C:\\$Recycle.Bin\\S-1\\desktop.ini")), None);
    }
}
