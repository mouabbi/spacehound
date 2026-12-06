//! When this account last started each program. Explorer keeps that for the
//! Start menu's "most used" list, under UserAssist in the registry: one value
//! per program, named after its path in ROT13, with the last run time inside.
//! An app folder whose files have not changed in a year may still be the app
//! you opened this morning. Read only.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::paths::key;
use crate::sys::{Hive, RegKey, known_folder};

const USER_ASSIST: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\UserAssist";
/// FILETIME counts 100 ns steps from 1601; Unix time starts 11644473600 s later.
const FILETIME_TO_UNIX_MS: i64 = 11_644_473_600_000;
/// Where the last run time sits in the 72-byte record Windows 7 and later write.
const LAST_RUN_AT: usize = 60;
/// How long a reading is reused before the registry is read again.
const FRESH_FOR: Duration = Duration::from_secs(30);

/// A program and when it was last started.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Launch {
    /// The program's path, as a key (see [`crate::paths::key`]).
    pub exe: String,
    /// Milliseconds since 1970.
    pub at: i64,
}

/// ROT13: each letter moves 13 places; everything else stays.
pub fn rot13(text: &str) -> String {
    text.chars()
        .map(|c| match c {
            'a'..='z' => (((c as u8 - b'a' + 13) % 26) + b'a') as char,
            'A'..='Z' => (((c as u8 - b'A' + 13) % 26) + b'A') as char,
            _ => c,
        })
        .collect()
}

/// The program a UserAssist value name stands for, or None when it is not a
/// program file (a shortcut, a Store app id, Explorer's own counters). Names
/// often start with a known folder's GUID instead of its path; `resolve`
/// turns that GUID into the folder.
pub fn decode_name(name: &str, resolve: impl Fn(&str) -> Option<PathBuf>) -> Option<PathBuf> {
    let plain = rot13(name);
    let path = if plain.starts_with('{') {
        let end = plain.find('}')?;
        let folder = resolve(plain.get(..=end)?)?;
        let rest = plain.get(end + 1..)?.trim_start_matches('\\');
        if rest.is_empty() {
            return None;
        }
        folder.join(rest)
    } else {
        PathBuf::from(plain)
    };
    let text = path.to_string_lossy();
    let absolute = text.as_bytes().get(1..3) == Some(b":\\".as_slice()) && text.as_bytes()[0].is_ascii_alphabetic();
    (absolute && text.to_lowercase().ends_with(".exe")).then_some(path)
}

/// The last run time in a UserAssist record, in milliseconds since 1970.
/// None when the record is too short (an older format) or was never run.
pub fn last_run(data: &[u8]) -> Option<i64> {
    let bytes: [u8; 8] = data.get(LAST_RUN_AT..LAST_RUN_AT + 8)?.try_into().ok()?;
    let filetime = u64::from_le_bytes(bytes);
    let ms = i64::try_from(filetime / 10_000).ok()? - FILETIME_TO_UNIX_MS;
    (filetime != 0 && ms > 0).then_some(ms)
}

/// Every program this account started from Explorer, the Start menu or the
/// taskbar, with the latest time for each.
pub fn read() -> Vec<Launch> {
    let Some(assist) = RegKey::open(Hive::CurrentUser, USER_ASSIST) else { return Vec::new() };
    let mut values = Vec::new();
    for guid in assist.subkeys() {
        if let Some(count) = assist.open_in(&format!("{guid}\\Count")) {
            values.extend(count.values());
        }
    }
    from_values(&values, known_folder)
}

/// The launches in a set of UserAssist values, the latest per program.
pub fn from_values(values: &[(String, Vec<u8>)], resolve: impl Fn(&str) -> Option<PathBuf>) -> Vec<Launch> {
    let mut latest: std::collections::HashMap<String, i64> = std::collections::HashMap::new();
    for (name, data) in values {
        let (Some(at), Some(path)) = (last_run(data), decode_name(name, &resolve)) else { continue };
        let entry = latest.entry(key(&path)).or_insert(at);
        *entry = (*entry).max(at);
    }
    latest.into_iter().map(|(exe, at)| Launch { exe, at }).collect()
}

/// The last reading and when it was taken.
type Reading = (Instant, Arc<Vec<Launch>>);
static CACHE: Mutex<Option<Reading>> = Mutex::new(None);

/// [`read`], reused for a few seconds: labels ask for it many times a second.
pub fn recent() -> Arc<Vec<Launch>> {
    let mut cache = match CACHE.lock() {
        Ok(cache) => cache,
        Err(poisoned) => poisoned.into_inner(),
    };
    if let Some((when, launches)) = cache.as_ref()
        && when.elapsed() < FRESH_FOR
    {
        return launches.clone();
    }
    let launches = Arc::new(read());
    *cache = Some((Instant::now(), launches.clone()));
    launches
}

#[cfg(test)]
mod tests {
    use super::*;

    fn resolve(guid: &str) -> Option<PathBuf> {
        match guid {
            "{6D809377-6AF0-444B-8957-A3773F02200E}" => Some(PathBuf::from("C:\\Program Files")),
            "{F1B32785-6FBA-4FCF-9D55-7B8E7F157091}" => Some(PathBuf::from("C:\\Users\\mo\\AppData\\Local")),
            _ => None,
        }
    }

    /// A 72-byte Windows 7+ record with this FILETIME as the last run.
    fn record(filetime: u64) -> Vec<u8> {
        let mut data = vec![0u8; 72];
        data[4..8].copy_from_slice(&7u32.to_le_bytes());
        data[60..68].copy_from_slice(&filetime.to_le_bytes());
        data
    }

    #[test]
    fn rot13_round_trips() {
        assert_eq!(rot13("Zbmvyyn Sversbk\\sversbk.rkr"), "Mozilla Firefox\\firefox.exe");
        assert_eq!(rot13(&rot13("C:\\Tools\\App 2.exe")), "C:\\Tools\\App 2.exe");
        assert_eq!(rot13("{6Q809377-6NS0-444O-8957-N3773S02200R}"), "{6D809377-6AF0-444B-8957-A3773F02200E}");
        assert_eq!(rot13("é-ü 3"), "é-ü 3");
    }

    #[test]
    fn decodes_names_with_known_folders() {
        let name = rot13("{6D809377-6AF0-444B-8957-A3773F02200E}\\Mozilla Firefox\\firefox.exe");
        assert_eq!(decode_name(&name, resolve), Some(PathBuf::from("C:\\Program Files\\Mozilla Firefox\\firefox.exe")));
        let name = rot13("{F1B32785-6FBA-4FCF-9D55-7B8E7F157091}\\CapCut\\Apps\\CapCut.exe");
        assert_eq!(decode_name(&name, resolve), Some(PathBuf::from("C:\\Users\\mo\\AppData\\Local\\CapCut\\Apps\\CapCut.exe")));
        let name = rot13("D:\\Games\\Game.EXE");
        assert_eq!(decode_name(&name, resolve), Some(PathBuf::from("D:\\Games\\Game.EXE")));
    }

    #[test]
    fn skips_what_is_not_a_program() {
        // Shortcuts, Store app ids, Explorer's counters, unknown folders, odd text.
        let skipped = [
            "{9E3995AB-1F9C-4F13-B827-48B24B6C7174}\\TaskBar\\Firefox.lnk",
            "Microsoft.Windows.Explorer",
            "UEME_CTLSESSION",
            "{00000000-0000-0000-0000-000000000000}\\app.exe",
            "{6D809377-6AF0-444B-8957-A3773F02200E}",
            "{6D809377-6AF0-444B-8957-A3773F02200E}\\",
            "{unclosed\\app.exe",
            "app.exe",
            "",
            "é:\\x.exe",
        ];
        for plain in skipped {
            assert_eq!(decode_name(&rot13(plain), resolve), None, "{plain}");
        }
    }

    #[test]
    fn reads_the_last_run_time() {
        // 2026-09-01 00:00:00 UTC.
        let unix_ms = 1_788_220_800_000i64;
        let filetime = ((unix_ms + FILETIME_TO_UNIX_MS) * 10_000) as u64;
        assert_eq!(last_run(&record(filetime)), Some(unix_ms));
        assert_eq!(last_run(&record(0)), None);
        // Before 1970, or too short to hold a time.
        assert_eq!(last_run(&record(10_000)), None);
        assert_eq!(last_run(&[0u8; 16]), None);
        assert_eq!(last_run(&[]), None);
        assert_eq!(last_run(&record(u64::MAX)).map(|ms| ms > 0), Some(true));
    }

    #[test]
    fn keeps_the_latest_run_of_each_program() {
        let at = |ms: i64| record(((ms + FILETIME_TO_UNIX_MS) * 10_000) as u64);
        let values = vec![
            (rot13("C:\\Tools\\app.exe"), at(1_000_000)),
            (rot13("c:\\tools\\APP.exe"), at(5_000_000)),
            (rot13("C:\\Tools\\other.exe"), vec![1, 2, 3]),
            (rot13("C:\\Tools\\never.exe"), record(0)),
        ];
        let launches = from_values(&values, resolve);
        assert_eq!(launches, vec![Launch { exe: "c:\\tools\\app.exe".into(), at: 5_000_000 }]);
    }

    #[test]
    fn reading_this_pc_does_not_fail() {
        for launch in read() {
            assert!(launch.at > 0);
            assert!(launch.exe.ends_with(".exe"), "{}", launch.exe);
        }
    }
}
