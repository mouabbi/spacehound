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
    let bin = drive_root.join("$Recycle.Bin");
    if let Some(sid) = user_sid() {
        let own = bin.join(sid);
        if fs::read_dir(&own).is_ok() {
            return Some(own);
        }
    }
    // Other accounts' folders are not readable, so the readable one is ours.
    fs::read_dir(&bin)
        .ok()?
        .flatten()
        .map(|entry| entry.path())
        .find(|path| crate::paths::name(path).starts_with("S-1-5-21-") && fs::read_dir(path).is_ok())
}

/// The `$I` record that goes with a `$R` item.
pub fn info_path(item: &Path) -> Option<PathBuf> {
    let name = crate::paths::name(item);
    let rest = name.strip_prefix("$R").or_else(|| name.strip_prefix("$r"))?;
    Some(item.with_file_name(format!("$I{rest}")))
}

/// Where a deleted item came from, read from its `$I` record.
pub fn original_path(item: &Path) -> Option<PathBuf> {
    static CACHE: OnceLock<Mutex<HashMap<PathBuf, Option<PathBuf>>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(found) = cache.lock().ok()?.get(item) {
        return found.clone();
    }
    let found = info_path(item).and_then(|info| fs::read(info).ok()).and_then(|bytes| parse_info(&bytes));
    if let Ok(mut map) = cache.lock() {
        map.insert(item.to_path_buf(), found.clone());
    }
    found
}

/// Version 1 (Vista to 8.1): the path is a fixed 520-byte field at 24.
/// Version 2 (Windows 10 and 11): a character count at 24, then the path.
fn parse_info(bytes: &[u8]) -> Option<PathBuf> {
    let version = u64::from_le_bytes(bytes.get(0..8)?.try_into().ok()?);
    let utf16 = |raw: &[u8]| -> String {
        let units: Vec<u16> = raw.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).take_while(|&u| u != 0).collect();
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_version_2_records() {
        let path = "C:\\Users\\Mo\\Downloads\\setup.exe";
        let units: Vec<u16> = path.encode_utf16().chain(std::iter::once(0)).collect();
        let mut bytes = Vec::new();
        bytes.extend(2u64.to_le_bytes());
        bytes.extend(1234u64.to_le_bytes());
        bytes.extend(0u64.to_le_bytes());
        bytes.extend((units.len() as u32).to_le_bytes());
        for u in units {
            bytes.extend(u.to_le_bytes());
        }
        assert_eq!(parse_info(&bytes), Some(PathBuf::from(path)));
    }

    #[test]
    fn pairs_r_with_i() {
        assert_eq!(info_path(Path::new("C:\\$Recycle.Bin\\S-1\\$RAB12CD.txt")), Some(PathBuf::from("C:\\$Recycle.Bin\\S-1\\$IAB12CD.txt")));
        assert_eq!(info_path(Path::new("C:\\$Recycle.Bin\\S-1\\desktop.ini")), None);
    }
}
