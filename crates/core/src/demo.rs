//! A made-up PC, for trying the interface and for screenshots. Reads and
//! deletes nothing.

use std::path::{Path, PathBuf};

use crate::browse::Culprit;
use crate::categories::CategoryId::{self, *};
use crate::classify::{Usage, UsageKind, is_whole, now_ms};
use crate::drives::{Drive, DriveKind, Space};
use crate::layout::{Layout, LayoutParts, Root};
use crate::scan::{Item, Phase, ScanHandle};

const GB: f64 = 1e9;
const HOME: &str = "C:\\Users\\you";

pub fn demo_drives() -> Vec<Drive> {
    vec![Drive::new('C', "Windows", "NTFS", DriveKind::System), Drive::new('D', "Games", "NTFS", DriveKind::Data)]
}

pub fn demo_space(drive: &Drive) -> Space {
    let (total, used) = if drive.is_system() { (512.0, 431.0) } else { (1000.0, 702.0) };
    Space { total: (total * GB) as u64, used: (used * GB) as u64, available: ((total - used) * GB) as u64 }
}

pub fn demo_layout(drive: &Drive) -> Layout {
    let home = PathBuf::from(HOME);
    let roots = vec![Root { path: home.clone(), category: Documents, hidden: Some(Developer) }, Root::new(drive.root.clone(), Documents)];
    Layout::new(LayoutParts { drive: drive.clone(), home, roots, look_only: None, skip: vec![], protected: vec![], managed: vec![] })
}

fn entries(drive: &Drive) -> Vec<(CategoryId, &'static str, f64, bool)> {
    if !drive.is_system() {
        return vec![
            (Apps, "D:\\SteamLibrary", 318.4, true),
            (Apps, "D:\\XboxGames", 96.2, true),
            (Apps, "D:\\Epic Games", 71.5, true),
            (Videos, "D:\\Recordings", 88.1, true),
            (Documents, "D:\\Backups", 61.7, true),
            (Documents, "D:\\Projects", 24.9, true),
            (Documents, "D:\\Win11_23H2_x64.iso", 6.6, false),
            (Photos, "D:\\Photos 2019-2023", 22.4, true),
            (Trash, "D:\\$Recycle.Bin\\S-1-5-21-demo\\old-recordings", 7.9, true),
        ];
    }
    vec![
        (Apps, "C:\\Program Files (x86)\\Steam", 64.0, true),
        (Apps, "C:\\Program Files\\Adobe", 18.2, true),
        (Apps, "C:\\Users\\you\\AppData\\Local\\Microsoft", 9.1, true),
        (Apps, "C:\\Users\\you\\AppData\\Local\\Programs", 6.7, true),
        (Apps, "C:\\ProgramData\\Package Cache", 3.4, true),
        (Apps, "C:\\Users\\you\\AppData\\Roaming\\Code", 2.3, true),
        (Apps, "C:\\Users\\you\\AppData\\Roaming\\discord", 1.6, true),
        (Developer, "C:\\Users\\you\\AppData\\Local\\Docker", 31.2, true),
        (Developer, "C:\\Users\\you\\AppData\\Local\\Android", 9.8, true),
        (Developer, "C:\\Users\\you\\.android", 6.2, true),
        (Developer, "C:\\Users\\you\\.rustup", 4.8, true),
        (Developer, "C:\\Users\\you\\.cargo", 3.1, true),
        (Developer, "C:\\Users\\you\\.nuget", 2.4, true),
        (Developer, "C:\\Users\\you\\.gradle", 1.9, true),
        (Photos, "C:\\Users\\you\\Pictures\\Camera Roll", 14.2, true),
        (Photos, "C:\\Users\\you\\Pictures\\Lightroom", 8.4, true),
        (Photos, "C:\\Users\\you\\Pictures\\Screenshots", 2.1, true),
        (Videos, "C:\\Users\\you\\Videos\\Captures", 22.5, true),
        (Videos, "C:\\Users\\you\\Videos\\Projects", 17.3, true),
        (Videos, "C:\\Users\\you\\Videos\\Screen Recording 2025-03-02 091402.mp4", 1.8, false),
        (Documents, "C:\\Users\\you\\Documents\\code", 41.2, true),
        (Documents, "C:\\Users\\you\\Downloads\\Win11_24H2_English_x64.iso", 6.1, false),
        (Documents, "C:\\Users\\you\\OneDrive\\Documents", 5.6, true),
        (Documents, "C:\\Users\\you\\Downloads\\Archive.zip", 3.2, false),
        (Documents, "C:\\xampp", 1.4, true),
        (Documents, "C:\\Users\\you\\Desktop\\thesis", 1.2, true),
        (Documents, "C:\\Users\\you\\Downloads\\VSCodeUserSetup-x64-1.96.0.exe", 0.1, false),
        (Music, "C:\\Users\\you\\Music\\FL Studio", 12.4, true),
        (Music, "C:\\Users\\you\\Music\\Library", 6.8, true),
        (System, "C:\\Windows.old", 18.4, true),
        (System, "C:\\hiberfil.sys", 12.8, false),
        (System, "C:\\pagefile.sys", 9.6, false),
        (System, "C:\\swapfile.sys", 0.3, false),
        (Caches, "C:\\Users\\you\\AppData\\Local\\npm-cache\\_cacache", 3.8, true),
        (Caches, "C:\\Users\\you\\AppData\\Local\\pip\\Cache\\http", 1.4, true),
        (Caches, "C:\\Users\\you\\AppData\\Local\\Temp\\WinGet", 1.2, true),
        (Caches, "C:\\Users\\you\\AppData\\Local\\Google\\Chrome\\User Data\\Default\\Cache\\Cache_Data", 1.1, true),
        (Caches, "C:\\Users\\you\\AppData\\Local\\NVIDIA\\DXCache\\dx12", 0.8, true),
        (Caches, "C:\\Users\\you\\AppData\\Local\\CrashDumps\\Discord.exe.18244.dmp", 0.4, false),
        (Trash, "C:\\$Recycle.Bin\\S-1-5-21-demo\\old-render.mov", 4.1, false),
        (Trash, "C:\\$Recycle.Bin\\S-1-5-21-demo\\node-projects-backup", 2.7, true),
        (Trash, "C:\\$Recycle.Bin\\S-1-5-21-demo\\setup-old.msi", 0.3, false),
    ]
}

fn items_of(drive: &Drive, category: CategoryId) -> Vec<Item> {
    entries(drive)
        .into_iter()
        .filter(|(c, ..)| *c == category)
        .map(|(_, path, size, dir)| Item { path: PathBuf::from(path), size: (size * GB) as u64, dir })
        .collect()
}

/// Fills in the made-up disk over a couple of seconds, like a real scan.
pub fn start_demo_scan(layout: &Layout) -> ScanHandle {
    let handle = ScanHandle::new();
    let worker = handle.clone();
    let drive = layout.drive.clone();
    std::thread::spawn(move || {
        let space = demo_space(&drive);
        worker.update(|s| s.space = space);
        for (category, path, size, dir) in entries(&drive) {
            if worker.cancelled() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(55));
            let bytes = (size * GB) as u64;
            worker.update(|s| {
                s.current = path.into();
                s.sizes[category.index()] += bytes;
                s.measured += bytes;
                s.items[category.index()].push(Item { path: PathBuf::from(path), size: bytes, dir });
            });
        }
        worker.update(|s| {
            let rest = s.unmeasured();
            s.sizes[System.index()] += rest;
            s.current.clear();
            s.phase = Phase::Done;
        });
    });
    handle
}

/// What clearing a category of the demo disk would remove.
pub fn demo_plan(category: CategoryId, layout: &Layout) -> Vec<Item> {
    items_of(&layout.drive, category)
}

fn hash(text: &str) -> f64 {
    let mut h: u32 = 2_166_136_261;
    for unit in text.encode_utf16() {
        h = (h ^ unit as u32).wrapping_mul(16_777_619);
    }
    h as f64 / 4_294_967_296.0
}

fn pool(category: CategoryId) -> &'static [&'static str] {
    match category {
        Apps => &["steamapps", "Resources", "locales", "Cache", "plugins", "bin", "resources.pak", "app.asar"],
        Developer => &["wsl", "toolchains", "registry", "packages", "system-images", "node_modules", "target", "build.log"],
        Photos => &["2024", "2023", "RAW", "Edits", "Exports", "IMG_2041.jpg", "Thumbnails"],
        Videos => &["Render Files", "Proxy Media", "Raw Footage", "Exports", "Final.mp4", "Draft 2.mp4"],
        Music => &["Projects", "Samples", "Bounces", "Plugins", "Presets", "mix-final.wav"],
        Caches => &["Cache_Data", "index-v5", "content-v2", "tmp", "blobs", "data_1"],
        Trash => &["exports", "renders", "build", "old", "backup.zip", "recording.mp4"],
        System => &["WinSxS", "System32", "Installer", "SoftwareDistribution", "Logs"],
        Documents => {
            &["node_modules", "renders", ".next", "target", "Screen Recording 2025-01-12 101500.mp4", "data", "Archive.zip", "notes.md"]
        }
    }
}

/// Made-up contents for a demo folder, so opening folders has something to show.
pub fn demo_children(category: CategoryId, path: &Path, size: u64, depth: usize) -> Vec<Item> {
    let text = path.to_string_lossy();
    let names = pool(category);
    let count = 4 + (hash(&text) * (names.len() as f64 - 3.0)) as usize;
    let start = (hash(&format!("{text}#")) * names.len() as f64) as usize;
    let picked: Vec<&str> = (0..count.min(names.len())).map(|i| names[(start + i) % names.len()]).collect();
    // About half the folders have one child holding most of the space, so there are culprits to find.
    let lopsided = hash(&format!("{text}!")) < 0.55;
    let weights: Vec<f64> = picked
        .iter()
        .enumerate()
        .map(|(i, n)| (1.0 / (i as f64 + 1.2)) * (0.6 + hash(&format!("{text}{n}"))) * if lopsided && i == 0 { 5.0 } else { 1.0 })
        .collect();
    let sum: f64 = weights.iter().sum();
    let mut items: Vec<Item> = picked
        .iter()
        .zip(&weights)
        .map(|(n, w)| Item {
            path: path.join(n),
            size: (size as f64 * w / sum) as u64,
            dir: depth < 7 && !n.contains('.') || n.starts_with('.') || *n == "node_modules",
        })
        .collect();
    items.sort_by_key(|item| std::cmp::Reverse(item.size));
    items
}

/// Demo stand-in for find_culprit: follows the made-up tree down.
pub fn demo_culprit(category: CategoryId, path: &Path, size: u64, depth: usize) -> Culprit {
    let mut chain = Vec::new();
    let mut current = Item { path: path.to_path_buf(), size, dir: true };
    for d in depth..depth + 6 {
        if !current.dir {
            break;
        }
        let kids = demo_children(category, &current.path, current.size, d);
        let Some(best) = kids.first().cloned() else { break };
        if (best.size as f64) < current.size as f64 * 0.5 {
            break;
        }
        chain.push(best.clone());
        let whole = is_whole(&best.path);
        current = best;
        if whole {
            break;
        }
    }
    let mut top = demo_children(category, path, size, depth);
    top.truncate(3);
    Culprit { chain, top }
}

/// Stable made-up dates between today and three years ago.
pub fn demo_usage(path: &Path) -> Usage {
    let text = path.to_string_lossy();
    let days = (hash(&format!("{text}@")).powi(2) * 1100.0) as i64;
    let opened = [".exe", ".mp4", ".iso", ".mov"].iter().any(|e| text.to_lowercase().ends_with(e));
    Usage { at: now_ms() - days * 24 * 3600 * 1000, kind: if opened { UsageKind::Opened } else { UsageKind::Changed } }
}
