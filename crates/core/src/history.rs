//! How long the last full scan of each drive took, so the next one can say
//! honestly how long is left. Bytes measured are a poor guide on their own: a
//! few big files go fast, millions of small ones slowly, so a scan can show
//! 55% after 8 seconds and still need 40 more. Kept in
//! %LOCALAPPDATA%\spacehound\scans.json. Errors are ignored: this only ever
//! improves the progress line.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::format::{capacity, gb};
use crate::t;

/// One finished scan of a drive.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct PastScan {
    /// How long it took, start to finish.
    pub seconds: f64,
    /// Bytes it measured.
    pub bytes: u64,
}

/// How far along a scan is, judged by how long the last one took.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Estimate {
    /// Time still to go. Zero once the scan has run longer than expected:
    /// it is then nearly done, but nobody knows how nearly.
    pub remaining: Duration,
    /// Share done, 0 to 0.99. Never 1 before the scan says it is done.
    pub fraction: f64,
}

/// Where the scan times are kept, or None when Windows names no AppData\Local.
pub fn file() -> Option<PathBuf> {
    let local = std::env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty())?;
    Some(PathBuf::from(local).join("spacehound").join("scans.json"))
}

/// The last full scan of the drive with this letter, if one finished before.
pub fn last_scan(letter: char) -> Option<PastScan> {
    last_scan_in(&file()?, letter)
}

/// Remembers a finished scan of the drive with this letter.
pub fn remember_scan(letter: char, scan: PastScan) {
    if let Some(file) = file() {
        remember_scan_in(&file, letter, scan);
    }
}

fn drive_key(letter: char) -> String {
    letter.to_ascii_uppercase().to_string()
}

fn load(file: &Path) -> BTreeMap<String, PastScan> {
    std::fs::read(file).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default()
}

pub fn last_scan_in(file: &Path, letter: char) -> Option<PastScan> {
    load(file).remove(&drive_key(letter)).filter(|s| s.seconds.is_finite() && s.seconds > 0.0)
}

pub fn remember_scan_in(file: &Path, letter: char, scan: PastScan) {
    if !scan.seconds.is_finite() || scan.seconds <= 0.0 {
        return;
    }
    let mut all = load(file);
    all.insert(drive_key(letter), scan);
    let Ok(text) = serde_json::to_vec_pretty(&all) else { return };
    if let Some(folder) = file.parent() {
        let _ = std::fs::create_dir_all(folder);
    }
    // Written beside it, then moved over it, so a crash never leaves half a file.
    let partial = file.with_extension("json.tmp");
    if std::fs::write(&partial, text).is_ok() && std::fs::rename(&partial, file).is_err() {
        let _ = std::fs::remove_file(&partial);
    }
}

/// How far along a scan is that has measured `measured` bytes in `elapsed`,
/// when the last one measured `past.bytes` in `past.seconds`. Goes by time,
/// which tracks the real work far better than bytes do; when this scan has
/// already measured more than the last one, the drive has grown and the
/// expected time grows with it.
pub fn estimate(past: &PastScan, measured: u64, elapsed: Duration) -> Estimate {
    let mut expected = past.seconds.max(0.1);
    if past.bytes > 0 && measured > past.bytes {
        expected *= measured as f64 / past.bytes as f64;
    }
    let spent = elapsed.as_secs_f64();
    let fraction = (spent / expected).clamp(0.0, 0.99);
    let remaining = Duration::try_from_secs_f64((expected - spent).max(0.0)).unwrap_or_default();
    Estimate { remaining, fraction }
}

// ---- the progress line ----------------------------------------------------------

/// What the progress line says while a scan measures, in parts, so a narrow
/// screen can drop some. The same words in both apps; the desktop only
/// capitalises the first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProgressWords {
    /// "38 GB of about 214 GB", or the count alone once it passes what the
    /// drive says is used, or when the drive says nothing.
    pub amount: String,
    /// "38 GB".
    pub measured: String,
    /// "12s", the time taken so far.
    pub elapsed: String,
    /// "about 40s left", when the last scan of this drive says how long it took.
    pub left: Option<String>,
}

impl ProgressWords {
    /// "measuring · 38 GB of about 214 GB · 12s · about 40s left".
    pub fn line(&self) -> String {
        let mut parts = vec![t!("scan.measuring"), &self.amount, &self.elapsed];
        parts.extend(self.left.as_deref());
        parts.join(" · ")
    }
}

/// The words for a scan that has measured `measured` bytes of the `used` the
/// drive reports, in `elapsed`. What was measured is set beside what is used,
/// never turned into a percent: big files go fast and small ones slowly, so a
/// share of the bytes can read 55% after 8 seconds of 52. Folders the drive
/// counts differently can take the count past what it says is used.
pub fn progress_words(measured: u64, used: u64, elapsed: Duration, estimate: Option<&Estimate>) -> ProgressWords {
    let amount = if used > 0 && measured <= used {
        t!("scan.of_about", done = rough_gb(measured), total = capacity(used))
    } else {
        rough_gb(measured)
    };
    ProgressWords { amount, measured: rough_gb(measured), elapsed: elapsed_words(elapsed), left: estimate.map(|e| time_left(e.remaining)) }
}

/// "38 GB", or "3.2 GB" while still small: a rough amount that is still being counted.
pub fn rough_gb(bytes: u64) -> String {
    if bytes >= 10_000_000_000 { capacity(bytes) } else { gb(bytes) }
}

/// "12s", "1m 12s", "1h 5m".
pub fn elapsed_words(elapsed: Duration) -> String {
    let s = elapsed.as_secs();
    if s < 60 {
        t!("time.secs", s = s)
    } else if s < 3600 {
        t!("time.mins_secs", m = s / 60, s = s % 60)
    } else {
        t!("time.hours_mins", h = s / 3600, m = s % 3600 / 60)
    }
}

/// "about 40s left", "about 1m 10s left", rounded up so it does not flicker.
/// Past the time the last scan took it is nearly done, but nobody knows how nearly.
pub fn time_left(remaining: Duration) -> String {
    let secs = remaining.as_secs_f64().ceil() as u64;
    let round_up = |step: u64| secs.div_ceil(step) * step;
    match secs {
        0 => t!("scan.almost_done").into(),
        1..=5 => t!("scan.seconds_left").into(),
        6..=59 => t!("scan.left", time = t!("time.secs", s = round_up(5))),
        60..=299 => match round_up(10) {
            whole if whole % 60 == 0 => t!("scan.left", time = t!("time.mins", m = whole / 60)),
            rounded => t!("scan.left", time = t!("time.mins_secs", m = rounded / 60, s = rounded % 60)),
        },
        _ => t!("scan.left", time = t!("time.mins", m = round_up(60) / 60)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::temp_folder;

    #[test]
    fn remembers_each_drive() {
        let base = temp_folder("history");
        let file = base.join("spacehound").join("scans.json");
        assert_eq!(last_scan_in(&file, 'C'), None);
        remember_scan_in(&file, 'c', PastScan { seconds: 52.0, bytes: 214_000_000_000 });
        remember_scan_in(&file, 'D', PastScan { seconds: 9.5, bytes: 700_000_000_000 });
        remember_scan_in(&file, 'C', PastScan { seconds: 48.0, bytes: 215_000_000_000 });
        assert_eq!(last_scan_in(&file, 'C'), Some(PastScan { seconds: 48.0, bytes: 215_000_000_000 }));
        assert_eq!(last_scan_in(&file, 'd').map(|s| s.bytes), Some(700_000_000_000));
        assert_eq!(last_scan_in(&file, 'E'), None);
        // Nonsense is not remembered.
        remember_scan_in(&file, 'E', PastScan { seconds: f64::NAN, bytes: 1 });
        assert_eq!(last_scan_in(&file, 'E'), None);
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn ignores_a_damaged_file() {
        let base = temp_folder("history-bad");
        let file = base.join("scans.json");
        std::fs::write(&file, b"{not json").unwrap();
        assert_eq!(last_scan_in(&file, 'C'), None);
        remember_scan_in(&file, 'C', PastScan { seconds: 3.0, bytes: 10 });
        assert_eq!(last_scan_in(&file, 'C').map(|s| s.seconds), Some(3.0));
        std::fs::write(&file, br#"{"C": {"seconds": -1, "bytes": 5}}"#).unwrap();
        assert_eq!(last_scan_in(&file, 'C'), None);
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn estimates_by_time() {
        let past = PastScan { seconds: 52.0, bytes: 214_000_000_000 };
        // 55% of the bytes after 8 seconds is still only 15% of the time.
        let early = estimate(&past, 118_000_000_000, Duration::from_secs(8));
        assert_eq!(early.remaining, Duration::from_secs(44));
        assert!((early.fraction - 8.0 / 52.0).abs() < 1e-9);
        // Running late: nearly done, nothing left to promise.
        let late = estimate(&past, 210_000_000_000, Duration::from_secs(60));
        assert_eq!(late.remaining, Duration::ZERO);
        assert_eq!(late.fraction, 0.99);
        // The drive grew by half since: expect half as long again.
        let grown = estimate(&PastScan { seconds: 10.0, bytes: 100 }, 150, Duration::from_secs(5));
        assert_eq!(grown.remaining, Duration::from_secs(10));
        // A broken record does not divide by zero.
        let odd = estimate(&PastScan { seconds: 0.0, bytes: 0 }, 5, Duration::ZERO);
        assert_eq!(odd.fraction, 0.0);
    }

    const GB: u64 = 1_000_000_000;

    fn line(measured: u64, used: u64, secs: u64, estimate: Option<Estimate>) -> String {
        progress_words(measured, used, Duration::from_secs(secs), estimate.as_ref()).line()
    }

    #[test]
    fn progress_says_what_was_measured_of_what_is_used_and_the_time_taken() {
        assert_eq!(line(38 * GB, 214 * GB, 12, None), "measuring · 38 GB of about 214 GB · 12s");
        assert_eq!(line(3_240_000_000, 214 * GB, 2, None), "measuring · 3.2 GB of about 214 GB · 2s");
        assert_eq!(line(45 * GB, 100 * GB, 72, None), "measuring · 45 GB of about 100 GB · 1m 12s");
        // Never a percent, even near the end.
        assert!(!line(99 * GB, 100 * GB, 9, None).contains('%'));
        // Counted past what the drive says is used, or the drive says nothing: the count stands alone.
        assert_eq!(line(130 * GB, 100 * GB, 600, None), "measuring · 130 GB · 10m 0s");
        assert_eq!(line(12_300_000_000, 0, 5, None), "measuring · 12 GB · 5s");
        let words = progress_words(38 * GB, 214 * GB, Duration::from_secs(3725), None);
        assert_eq!((words.measured.as_str(), words.elapsed.as_str(), words.left), ("38 GB", "1h 2m", None));
    }

    #[test]
    fn progress_says_the_time_left_when_the_last_scan_took_a_known_time() {
        let past = PastScan { seconds: 52.0, bytes: 214 * GB };
        // 55% of the bytes after 8 seconds is not 55% of the way.
        let early = estimate(&past, 118 * GB, Duration::from_secs(8));
        assert_eq!(line(118 * GB, 214 * GB, 8, Some(early)), "measuring · 118 GB of about 214 GB · 8s · about 45s left");
        let late = estimate(&past, 210 * GB, Duration::from_secs(60));
        assert_eq!(line(210 * GB, 214 * GB, 60, Some(late)), "measuring · 210 GB of about 214 GB · 1m 0s · almost done");
    }

    #[test]
    fn time_left_is_rounded_up() {
        let left = |secs: f64| time_left(Duration::from_secs_f64(secs));
        assert_eq!(left(0.0), "almost done");
        assert_eq!(left(0.4), "a few seconds left");
        assert_eq!(left(5.0), "a few seconds left");
        assert_eq!(left(6.0), "about 10s left");
        assert_eq!(left(40.0), "about 40s left");
        assert_eq!(left(41.0), "about 45s left");
        assert_eq!(left(59.5), "about 1m left");
        assert_eq!(left(61.0), "about 1m 10s left");
        assert_eq!(left(119.0), "about 2m left");
        assert_eq!(left(130.0), "about 2m 10s left");
        assert_eq!(left(299.0), "about 5m left");
        assert_eq!(left(301.0), "about 6m left");
    }

    #[test]
    fn elapsed_time_reads_short() {
        assert_eq!(elapsed_words(Duration::from_millis(12_900)), "12s");
        assert_eq!(elapsed_words(Duration::from_secs(60)), "1m 0s");
        assert_eq!(elapsed_words(Duration::from_secs(3725)), "1h 2m");
    }
}
