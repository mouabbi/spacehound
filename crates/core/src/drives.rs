use std::path::PathBuf;

use serde::Serialize;

use crate::sys::{self, DriveType};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum DriveKind {
    /// The drive Windows runs from.
    System,
    /// Another internal drive.
    Data,
    /// A USB stick or memory card.
    Removable,
}

#[derive(Clone, Debug, Serialize)]
pub struct Drive {
    /// Stable id, "C:".
    pub id: String,
    pub letter: char,
    /// "C:".
    pub name: String,
    /// "C:\".
    pub root: PathBuf,
    /// Volume label, e.g. "Windows" or "Games"; may be empty.
    pub label: String,
    /// "NTFS", "exFAT", ...
    pub fstype: String,
    pub kind: DriveKind,
    pub read_only: bool,
}

impl Drive {
    pub fn new(letter: char, label: &str, fstype: &str, kind: DriveKind) -> Drive {
        Drive {
            id: format!("{letter}:"),
            letter,
            name: format!("{letter}:"),
            root: PathBuf::from(format!("{letter}:\\")),
            label: label.into(),
            fstype: fstype.into(),
            kind,
            read_only: false,
        }
    }

    pub fn root_text(&self) -> String {
        format!("{}:\\", self.letter)
    }

    pub fn is_system(&self) -> bool {
        self.kind == DriveKind::System
    }

    /// "NTFS · Windows · system drive".
    pub fn detail(&self) -> String {
        let mut parts = vec![self.fstype.clone()];
        if !self.label.is_empty() {
            parts.push(self.label.clone());
        }
        parts.push(
            match self.kind {
                DriveKind::System => "system drive",
                DriveKind::Data => "data drive",
                DriveKind::Removable => "removable",
            }
            .into(),
        );
        if self.read_only {
            parts.push("read-only".into());
        }
        parts.retain(|p| !p.is_empty());
        parts.join(" · ")
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Space {
    /// Capacity in bytes.
    pub total: u64,
    /// Free bytes this account can use.
    pub available: u64,
    /// Bytes in use.
    pub used: u64,
}

/// The letter of the drive Windows runs from.
pub fn system_letter() -> char {
    std::env::var("SystemDrive").ok().and_then(|d| d.chars().next()).map(|c| c.to_ascii_uppercase()).unwrap_or('C')
}

/// Internal and removable drives that are ready, the system drive first.
pub fn list_drives() -> Vec<Drive> {
    let system = system_letter();
    let mut drives: Vec<Drive> = sys::logical_drives()
        .into_iter()
        .filter_map(|letter| {
            let root = format!("{letter}:\\");
            let kind = match sys::drive_type(&root) {
                DriveType::Fixed if letter == system => DriveKind::System,
                DriveType::Fixed => DriveKind::Data,
                DriveType::Removable => DriveKind::Removable,
                DriveType::Other => return None,
            };
            // A card reader with no card has no volume: leave it out.
            let info = sys::volume_info(&root)?;
            let mut drive = Drive::new(letter, &info.label, &info.fstype, kind);
            drive.read_only = info.read_only;
            Some(drive)
        })
        .collect();
    drives.sort_by_key(|d| (!d.is_system(), d.letter));
    drives
}

/// The drive asked for with --drive: its number in the list, its letter
/// ("d", "D:", "D:\"), its label, or any path on it. The first drive when
/// nothing was asked for.
pub fn pick_drive<'a>(wanted: Option<&str>, drives: &'a [Drive]) -> Option<&'a Drive> {
    let Some(wanted) = wanted.map(str::trim).filter(|w| !w.is_empty()) else {
        return drives.first();
    };
    if let Ok(n) = wanted.parse::<usize>() {
        return n.checked_sub(1).and_then(|i| drives.get(i));
    }
    let lower = wanted.to_lowercase();
    let first = lower.chars().next()?;
    if (lower.len() == 1 || lower.as_bytes().get(1) == Some(&b':'))
        && let Some(drive) = drives.iter().find(|d| d.letter.to_ascii_lowercase() == first)
    {
        return Some(drive);
    }
    drives.iter().find(|d| !d.label.is_empty() && d.label.to_lowercase() == lower)
}

pub fn disk_space(drive: &Drive) -> Space {
    match sys::disk_space(&drive.root_text()) {
        Some((total, available, free)) => Space { total, available, used: total.saturating_sub(free) },
        None => Space::default(),
    }
}

/// Free space this account can use on a drive right now, in bytes.
pub fn free_now(drive: &Drive) -> u64 {
    disk_space(drive).available
}

/// How free space on a drive moved across a removal or a clearing: what the
/// drive itself reports, not what spacehound meant to free. Moving something
/// to the Recycle Bin frees nothing until the bin is emptied, and other apps
/// write to the drive meanwhile; this tells the person what really happened.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct FreeChange {
    /// Free bytes before, as read right before acting.
    pub before: u64,
    /// Free bytes after, read again.
    pub after: u64,
}

/// Changes smaller than this are other apps writing, not the removal.
const NOISE: u64 = 1_000_000;

impl FreeChange {
    /// Reads the drive's free space again and compares it with `before`,
    /// which [`free_now`] read right before the removal or clearing.
    pub fn since(drive: &Drive, before: u64) -> FreeChange {
        FreeChange { before, after: free_now(drive) }
    }

    /// Bytes gained; negative when free space went down.
    pub fn gained(&self) -> i64 {
        i128::from(self.after).saturating_sub(i128::from(self.before)).clamp(i64::MIN.into(), i64::MAX.into()) as i64
    }

    /// One line for the person: "6.5 GB more free space · 21.3 GB free now".
    /// `in_bin` says the item went to the Recycle Bin, which explains why
    /// nothing changed.
    pub fn words(&self, in_bin: bool) -> String {
        let now = crate::format::gb(self.after);
        let gained = self.gained();
        if gained.unsigned_abs() < NOISE {
            return if in_bin {
                format!("Free space did not change · it is in the Recycle Bin until you empty it · {now} free.")
            } else {
                format!("Free space did not change · {now} free.")
            };
        }
        if gained > 0 {
            format!("{} more free space · {now} free now.", crate::format::size(gained.unsigned_abs()))
        } else {
            format!(
                "{} less free space · other apps wrote to the drive meanwhile · {now} free now.",
                crate::format::size(gained.unsigned_abs())
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tells_how_free_space_moved() {
        const GB: u64 = 1_000_000_000;
        let change = |before: u64, after: u64| FreeChange { before, after };
        assert_eq!(change(10 * GB, 16_500_000_000).gained(), 6_500_000_000);
        assert_eq!(change(10 * GB, 16_500_000_000).words(false), "6.5 GB more free space · 16.5 GB free now.");
        assert_eq!(change(10 * GB, 10 * GB + 4_096).words(false), "Free space did not change · 10.0 GB free.");
        assert_eq!(
            change(10 * GB, 10 * GB).words(true),
            "Free space did not change · it is in the Recycle Bin until you empty it · 10.0 GB free."
        );
        assert_eq!(
            change(10 * GB, 9 * GB).words(false),
            "1.0 GB less free space · other apps wrote to the drive meanwhile · 9.0 GB free now."
        );
        assert_eq!(change(0, u64::MAX).gained(), i64::MAX);
        // Read from a real drive: nothing removed, so next to nothing moved.
        if let Some(drive) = list_drives().into_iter().next() {
            let before = free_now(&drive);
            assert!(before > 0);
            assert!(FreeChange::since(&drive, before).gained().unsigned_abs() < 10 * GB);
        }
    }

    #[test]
    fn picks_by_number_letter_and_label() {
        let drives = vec![Drive::new('C', "Windows", "NTFS", DriveKind::System), Drive::new('D', "Games", "NTFS", DriveKind::Data)];
        assert_eq!(pick_drive(None, &drives).unwrap().letter, 'C');
        assert_eq!(pick_drive(Some("2"), &drives).unwrap().letter, 'D');
        assert_eq!(pick_drive(Some("d:"), &drives).unwrap().letter, 'D');
        assert_eq!(pick_drive(Some("D:\\Games\\x"), &drives).unwrap().letter, 'D');
        assert_eq!(pick_drive(Some("games"), &drives).unwrap().letter, 'D');
        assert!(pick_drive(Some("3"), &drives).is_none());
        assert!(pick_drive(Some("0"), &drives).is_none());
    }
}
