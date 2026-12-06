//! What System data is made of, and the official way to shrink each part.
//! System data is often a quarter of a drive, and "Windows manages this" is
//! no answer: the hibernation file, a previous Windows and the update cache
//! can each be gigabytes that Windows' own tools give back. Read only: this
//! explains, it removes nothing.

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use serde::Serialize;

use crate::categories::CategoryId;
use crate::layout::Layout;
use crate::paths::key;
use crate::scan::{Phase, ScanSnapshot, dir_size};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PartKind {
    PageFile,
    Hibernation,
    SwapFile,
    WindowsOld,
    UpgradeFiles,
    UpdateCache,
    RestorePoints,
    ComponentStore,
    OtherAccounts,
    OtherFiles,
    NotMeasured,
}

/// One part of System data.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SystemPart {
    pub kind: PartKind,
    /// "Hibernation file".
    pub name: &'static str,
    /// None when it cannot be known without administrator rights, or must
    /// not be added up (the component store).
    pub size: Option<u64>,
    /// What it is, in one line.
    pub about: &'static str,
    /// The official way to make it smaller, or None when Windows sizes it itself.
    pub shrink: Option<&'static str>,
    /// Where it is, when it is one file or folder.
    pub path: Option<PathBuf>,
}

/// What the breakdown needs beyond the scan, read from the drive.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SystemFacts {
    /// True on the drive Windows runs from.
    pub system_drive: bool,
    /// Bytes in Windows Update's download folder; None when it cannot be read.
    pub update_cache: Option<u64>,
    /// True when a Windows.old folder is there, measured or not.
    pub windows_old: bool,
}

impl SystemFacts {
    /// Reads them from the drive the layout describes. Measures one folder
    /// (SoftwareDistribution\Download), usually small.
    pub fn read(layout: &Layout) -> SystemFacts {
        let root = &layout.drive.root;
        let system_drive = layout.drive.is_system();
        let update_cache = system_drive.then(|| update_cache(root)).flatten();
        SystemFacts { system_drive, update_cache, windows_old: root.join("Windows.old").is_dir() }
    }
}

fn update_cache(root: &Path) -> Option<u64> {
    let folder = root.join("Windows\\SoftwareDistribution\\Download");
    std::fs::read_dir(&folder).ok()?;
    let measure = dir_size(&folder, &AtomicBool::new(false));
    (!measure.denied).then_some(measure.bytes)
}

const PAGE_FILE: (&str, &str, Option<&str>) = (
    "Page file",
    "Memory Windows moves to the disk when RAM runs short.",
    Some("Windows sizes it itself · change it only if you must, in Advanced system settings › Performance › Virtual memory."),
);
const HIBERNATION: (&str, &str, Option<&str>) = (
    "Hibernation file",
    "A copy of memory, so the PC can hibernate and start fast.",
    Some("If you never hibernate, turn it off with powercfg /h off in an administrator terminal."),
);
const SWAP_FILE: (&str, &str, Option<&str>) = ("Swap file", "Lets Windows pause Store apps to save memory. Windows keeps it small.", None);
const WINDOWS_OLD: (&str, &str, Option<&str>) = (
    "Previous Windows",
    "Windows.old: the Windows you had before the last upgrade, kept so you can go back.",
    Some("Storage Sense or Disk Cleanup › Previous Windows installation(s) removes it."),
);
const UPGRADE: (&str, &str, Option<&str>) = (
    "Upgrade leftovers",
    "Files left behind by a Windows upgrade.",
    Some("Storage Sense or Disk Cleanup › Temporary Windows installation files removes them."),
);
const UPDATE_CACHE: (&str, &str, Option<&str>) = (
    "Windows Update cache",
    "Updates Windows downloaded, most of them already installed.",
    Some("Storage Sense or Disk Cleanup removes them."),
);
const UPDATE_CACHE_LOCKED: &str = "Updates Windows downloaded. This account may not read the folder, so its size is not known.";
const RESTORE_POINTS: (&str, &str, Option<&str>) = (
    "Restore points",
    "Snapshots System Restore can go back to. Their size needs administrator rights to read.",
    Some("See, limit or delete them in System Protection settings (sysdm.cpl › System Protection › Configure)."),
);
const COMPONENT_STORE: (&str, &str, Option<&str>) = (
    "Component store",
    "WinSxS: Windows' own components. Hard links make it look bigger than it is, so it is not added up.",
    Some("Disk Cleanup › Clean up system files › Windows Update Cleanup."),
);
const OTHER_ACCOUNTS: (&str, &str, Option<&str>) = (
    "Other accounts",
    "Files of the other accounts on this PC.",
    Some("Sign in as them to clean up, or remove an account you no longer use in Settings › Accounts."),
);
const OTHER_FILES: (&str, &str, Option<&str>) =
    ("Other system files", "Smaller files Windows keeps: crash logs, account settings, Store app folders.", None);
const NOT_MEASURED: (&str, &str, Option<&str>) =
    ("Not measured", "Windows itself, restore points and folders this account may not read: the drive counts them as used.", None);

fn part(kind: PartKind, (name, about, shrink): (&'static str, &'static str, Option<&'static str>), size: Option<u64>) -> SystemPart {
    SystemPart { kind, name, size, about, shrink, path: None }
}

/// Which part a System data item belongs to, from where it is on the drive.
fn kind_of(path: &Path, drive_root: &Path) -> PartKind {
    let drive = key(drive_root);
    let target = key(path);
    let top = target.strip_prefix(&drive).unwrap_or(&target).trim_start_matches('\\');
    match top {
        "pagefile.sys" => PartKind::PageFile,
        "hiberfil.sys" => PartKind::Hibernation,
        "swapfile.sys" => PartKind::SwapFile,
        "windows.old" => PartKind::WindowsOld,
        "$windows.~bt" | "$windows.~ws" | "$getcurrent" => PartKind::UpgradeFiles,
        // C:\Users\guest; this account's own settings (C:\Users\mo\NTUSER.DAT) are deeper.
        _ if path.parent().is_some_and(|p| key(p) == key(&drive_root.join("Users"))) => PartKind::OtherAccounts,
        _ => PartKind::OtherFiles,
    }
}

/// The parts of System data on a scanned drive, biggest first, unknown sizes
/// last. Measured parts and "Not measured" add up to the System data total;
/// the Windows Update cache is taken out of "Not measured", where the scan
/// counted it. Empty until the scan is done.
pub fn breakdown(scan: &ScanSnapshot, drive_root: &Path, facts: &SystemFacts) -> Vec<SystemPart> {
    if scan.phase != Phase::Done {
        return Vec::new();
    }
    let kinds = [
        (PartKind::PageFile, PAGE_FILE),
        (PartKind::Hibernation, HIBERNATION),
        (PartKind::SwapFile, SWAP_FILE),
        (PartKind::WindowsOld, WINDOWS_OLD),
        (PartKind::UpgradeFiles, UPGRADE),
        (PartKind::OtherAccounts, OTHER_ACCOUNTS),
        (PartKind::OtherFiles, OTHER_FILES),
    ];
    let mut parts = Vec::new();
    for (kind, words) in kinds {
        let items: Vec<_> = scan.items(CategoryId::System).iter().filter(|i| kind_of(&i.path, drive_root) == kind).collect();
        let size: u64 = items.iter().map(|i| i.size).sum();
        let unreadable_old = kind == PartKind::WindowsOld && facts.windows_old && size == 0;
        if size == 0 && !unreadable_old {
            continue;
        }
        let mut p = part(kind, words, (!unreadable_old).then_some(size));
        p.path = match items.as_slice() {
            [one] => Some(one.path.clone()),
            _ if unreadable_old => Some(drive_root.join("Windows.old")),
            _ => None,
        };
        parts.push(p);
    }
    let mut unmeasured = scan.unmeasured();
    if facts.system_drive {
        let windows = drive_root.join("Windows");
        let mut update = match facts.update_cache {
            Some(bytes) => part(PartKind::UpdateCache, UPDATE_CACHE, Some(bytes.min(unmeasured))),
            None => SystemPart { about: UPDATE_CACHE_LOCKED, ..part(PartKind::UpdateCache, UPDATE_CACHE, None) },
        };
        update.path = Some(windows.join("SoftwareDistribution\\Download"));
        unmeasured -= update.size.unwrap_or(0);
        if update.size != Some(0) {
            parts.push(update);
        }
        parts.push(SystemPart {
            path: Some(drive_root.join("System Volume Information")),
            ..part(PartKind::RestorePoints, RESTORE_POINTS, None)
        });
        parts.push(SystemPart { path: Some(windows.join("WinSxS")), ..part(PartKind::ComponentStore, COMPONENT_STORE, None) });
    }
    if unmeasured > 0 {
        parts.push(part(PartKind::NotMeasured, NOT_MEASURED, Some(unmeasured)));
    }
    parts.sort_by_key(|p| (p.size.is_none(), std::cmp::Reverse(p.size)));
    parts
}

/// [`breakdown`] of a scanned drive, reading what the scan did not.
pub fn system_data(scan: &ScanSnapshot, layout: &Layout) -> Vec<SystemPart> {
    if scan.phase != Phase::Done {
        return Vec::new();
    }
    breakdown(scan, &layout.drive.root, &SystemFacts::read(layout))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::drives::Space;
    use crate::scan::Item;

    const GB: u64 = 1_000_000_000;

    fn scan(items: &[(&str, u64)], unmeasured: u64) -> ScanSnapshot {
        let mut snap = ScanSnapshot { phase: Phase::Done, ..ScanSnapshot::default() };
        let measured: u64 = items.iter().map(|(_, s)| s).sum::<u64>() + 50 * GB;
        snap.sizes[CategoryId::Apps.index()] = 50 * GB;
        for (path, size) in items {
            snap.items[CategoryId::System.index()].push(Item { path: PathBuf::from(path), size: *size, dir: path.ends_with(".old") });
            snap.sizes[CategoryId::System.index()] += size;
        }
        snap.measured = measured;
        snap.space = Space { total: 500 * GB, used: measured + unmeasured, available: 500 * GB - measured - unmeasured };
        snap.sizes[CategoryId::System.index()] += unmeasured;
        snap
    }

    fn facts(update_cache: Option<u64>) -> SystemFacts {
        SystemFacts { system_drive: true, update_cache, windows_old: false }
    }

    #[test]
    fn explains_each_part_and_adds_up() {
        let snap = scan(
            &[
                ("C:\\pagefile.sys", 16 * GB),
                ("C:\\hiberfil.sys", 12 * GB),
                ("C:\\swapfile.sys", GB / 64),
                ("C:\\Windows.old", 20 * GB),
                ("C:\\$WINDOWS.~BT", GB),
                ("C:\\Users\\guest", 3 * GB),
                ("C:\\Users\\old", 2 * GB),
                ("C:\\Users\\mo\\NTUSER.DAT", GB / 100),
                ("C:\\DumpStack.log", 8_192),
            ],
            40 * GB,
        );
        let parts = breakdown(&snap, Path::new("C:\\"), &facts(Some(3 * GB)));
        let names: Vec<(&str, Option<u64>)> = parts.iter().map(|p| (p.name, p.size)).collect();
        assert_eq!(
            names,
            vec![
                ("Not measured", Some(37 * GB)),
                ("Previous Windows", Some(20 * GB)),
                ("Page file", Some(16 * GB)),
                ("Hibernation file", Some(12 * GB)),
                ("Other accounts", Some(5 * GB)),
                ("Windows Update cache", Some(3 * GB)),
                ("Upgrade leftovers", Some(GB)),
                ("Swap file", Some(GB / 64)),
                ("Other system files", Some(GB / 100 + 8_192)),
                ("Restore points", None),
                ("Component store", None),
            ]
        );
        let known: u64 = parts.iter().filter_map(|p| p.size).sum();
        assert_eq!(known, snap.size(CategoryId::System), "the parts add up to System data");
        let hibernation = parts.iter().find(|p| p.kind == PartKind::Hibernation).unwrap();
        assert_eq!(hibernation.shrink, Some("If you never hibernate, turn it off with powercfg /h off in an administrator terminal."));
        assert_eq!(hibernation.path.as_deref(), Some(Path::new("C:\\hiberfil.sys")));
        assert!(parts.iter().find(|p| p.kind == PartKind::ComponentStore).unwrap().shrink.unwrap().contains("Windows Update Cleanup"));
        assert!(parts.iter().find(|p| p.kind == PartKind::RestorePoints).unwrap().about.contains("administrator"));
        for p in &parts {
            assert!(p.about.ends_with('.') && p.shrink.is_none_or(|s| s.ends_with('.')), "{}", p.name);
        }
    }

    #[test]
    fn says_what_it_cannot_know() {
        let mut snap = scan(&[("D:\\pagefile.sys", 8 * GB)], 2 * GB);
        // A data drive: no Windows there, so no update cache or restore points to explain.
        let parts = breakdown(&snap, Path::new("D:\\"), &SystemFacts::default());
        assert_eq!(parts.iter().map(|p| p.kind).collect::<Vec<_>>(), [PartKind::PageFile, PartKind::NotMeasured]);

        // A Windows.old this account may not read, and an update cache it may not either.
        let unread = SystemFacts { system_drive: true, update_cache: None, windows_old: true };
        let parts = breakdown(&snap, Path::new("C:\\"), &unread);
        let old = parts.iter().find(|p| p.kind == PartKind::WindowsOld).unwrap();
        assert_eq!((old.size, old.path.as_deref()), (None, Some(Path::new("C:\\Windows.old"))));
        let update = parts.iter().find(|p| p.kind == PartKind::UpdateCache).unwrap();
        assert_eq!(update.size, None);
        assert!(update.about.contains("not known"));
        assert_eq!(parts.iter().find(|p| p.kind == PartKind::NotMeasured).unwrap().size, Some(2 * GB));

        // An empty update cache is not worth a line; nothing is listed before the scan ends.
        assert!(breakdown(&snap, Path::new("C:\\"), &facts(Some(0))).iter().all(|p| p.kind != PartKind::UpdateCache));
        snap.phase = Phase::Scanning;
        assert!(breakdown(&snap, Path::new("C:\\"), &facts(Some(0))).is_empty());
    }

    #[test]
    fn reading_this_pc_does_not_fail() {
        let drive = crate::drives::Drive::new(crate::drives::system_letter(), "Windows", "NTFS", crate::drives::DriveKind::System);
        let layout = crate::layout::Layout::new(crate::layout::LayoutParts {
            home: PathBuf::from("C:\\Users\\nobody"),
            drive,
            roots: vec![],
            look_only: None,
            skip: vec![],
            protected: vec![],
            managed: vec![],
        });
        let facts = SystemFacts::read(&layout);
        assert!(facts.system_drive);
    }
}
