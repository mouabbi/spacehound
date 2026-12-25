//! A made-up PC, for trying the interface and for screenshots. Reads and
//! deletes nothing.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::apps::{InstalledApp, InstalledApps};
use crate::browse::Culprit;
use crate::categories::CategoryId::{self, *};
use crate::classify::{Usage, UsageKind, is_whole, now_ms};
use crate::developer::{DevFolder, DevKind, DiskKind, VirtualDisk, shrink_steps};
use crate::drives::{Drive, DriveKind, Space};
use crate::history::PastScan;
use crate::layout::{Layout, LayoutParts, Root};
use crate::saved::SavedScan;
use crate::scan::{Item, LargeFile, Phase, ScanHandle, ScanSnapshot};
use crate::system_data::SystemFacts;

const GB: f64 = 1e9;
/// How long the made-up scan takes per entry.
const STEP: std::time::Duration = std::time::Duration::from_millis(55);
const HOME: &str = "C:\\Users\\you";

pub fn demo_drives() -> Vec<Drive> {
    vec![Drive::new('C', "Windows", "NTFS", DriveKind::System), Drive::new('D', "Games", "NTFS", DriveKind::Data)]
}

pub fn demo_space(drive: &Drive) -> Space {
    let (total, used) = if drive.is_system() { (512.0, 431.0) } else { (1000.0, 702.0) };
    Space { total: (total * GB) as u64, used: (used * GB) as u64, available: ((total - used) * GB) as u64 }
}

pub fn demo_layout(drive: &Drive) -> Layout {
    // Labels on the made-up PC must not depend on what this PC has installed:
    // it has its own apps.
    let apps = demo_apps();
    crate::apps::set_installed(apps.clone());
    let home = PathBuf::from(HOME);
    let mut roots = vec![
        Root { path: home.clone(), category: Documents, hidden: Some(Developer), name: None },
        Root::new(drive.root.clone(), Documents),
    ];
    // Its caches go by name, as a real scan's do.
    roots.extend(DEMO_CACHES.iter().map(|(path, app)| Root::named(PathBuf::from(path), Caches, crate::t!("cache.of", app = app))));
    Layout::new(LayoutParts { drive: drive.clone(), home, roots, look_only: None, skip: vec![], protected: vec![], managed: vec![] })
        .with_apps(apps)
}

/// The made-up PC's installed apps: Discord lives in AppData, as on a real
/// PC, so its folder shows as an installed app with an Uninstall button.
fn demo_apps() -> Arc<InstalledApps> {
    let folder = PathBuf::from(DEMO_DISCORD);
    let uninstall = format!("\"{}\" --uninstall", folder.join("Update.exe").display());
    Arc::new(InstalledApps::new(vec![InstalledApp { name: "Discord".into(), folder, uninstall: Some(uninstall) }]))
}

const DEMO_DISCORD: &str = "C:\\Users\\you\\AppData\\Local\\Discord";

/// The made-up PC's caches listed as one item each, and the apps they are of.
const DEMO_CACHES: [(&str, &str); 5] = [
    ("C:\\Users\\you\\AppData\\Local\\CapCut\\User Data\\Cache", "CapCut"),
    ("C:\\Users\\you\\AppData\\Local\\npm-cache", "npm"),
    ("C:\\Users\\you\\AppData\\Roaming\\discord\\Cache", "Discord"),
    ("C:\\Users\\you\\AppData\\Local\\Google\\Chrome\\User Data\\Default\\Cache", "Chrome"),
    ("C:\\Users\\you\\AppData\\Local\\pip\\Cache", "pip"),
];

/// What the made-up PC's System data is made of, as the real one would be
/// read: no update cache to measure here.
pub fn demo_system_facts(drive: &Drive) -> SystemFacts {
    SystemFacts {
        system_drive: drive.is_system(),
        update_cache: drive.is_system().then_some(2_300_000_000),
        windows_old: drive.is_system(),
    }
}

/// Made-up project folders that rebuild, biggest first, for the developer
/// quick wins of the made-up PC.
pub fn demo_developer(drive: &Drive) -> Vec<DevFolder> {
    let day = 24 * 3600 * 1000;
    let folder = |path: &str, gb: f64, days: i64, kind: DevKind| DevFolder {
        path: PathBuf::from(path),
        size: (gb * GB) as u64,
        newest: Some(now_ms() - days * day),
        kind,
    };
    if !drive.is_system() {
        return vec![folder("D:\\Projects\\game-engine\\target", 6.2, 210, DevKind::RustTarget)];
    }
    vec![
        folder("C:\\Users\\you\\Documents\\code\\shop\\node_modules", 7.6, 400, DevKind::NodeModules),
        folder("C:\\Users\\you\\Documents\\code\\api\\target", 5.1, 3, DevKind::RustTarget),
        folder("C:\\Users\\you\\Documents\\code\\ml\\.venv", 3.4, 95, DevKind::PythonEnv),
        folder("C:\\Users\\you\\Documents\\code\\site\\.next", 1.1, 20, DevKind::BuildCache),
        folder("C:\\Users\\you\\Desktop\\thesis\\node_modules", 0.6, 800, DevKind::NodeModules),
    ]
}

/// Made-up WSL and Docker disks.
pub fn demo_virtual_disks(drive: &Drive) -> Vec<VirtualDisk> {
    if !drive.is_system() {
        return Vec::new();
    }
    [
        ("Docker Desktop", "C:\\Users\\you\\AppData\\Local\\Docker\\wsl\\disk\\docker_data.vhdx", 24.6, DiskKind::Docker),
        (
            "Ubuntu",
            "C:\\Users\\you\\AppData\\Local\\Packages\\CanonicalGroupLimited.Ubuntu_79rhkp1fndgsc\\LocalState\\ext4.vhdx",
            11.8,
            DiskKind::Wsl,
        ),
    ]
    .into_iter()
    .map(|(name, path, gb, kind)| VirtualDisk {
        name: name.into(),
        path: PathBuf::from(path),
        size: (gb * GB) as u64,
        kind,
        steps: shrink_steps(kind, name, Path::new(path)),
    })
    .collect()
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
        (Apps, "C:\\Users\\you\\AppData\\Local\\JetBrains", 9.1, true),
        (Apps, "C:\\Users\\you\\AppData\\Local\\Programs", 6.7, true),
        (Apps, "C:\\ProgramData\\Package Cache", 3.4, true),
        (Apps, "C:\\Users\\you\\AppData\\Roaming\\Code", 2.3, true),
        (Apps, "C:\\Users\\you\\AppData\\Roaming\\discord", 1.6, true),
        (Apps, DEMO_DISCORD, 0.4, true),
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
        (Caches, "C:\\Users\\you\\AppData\\Local\\CapCut\\User Data\\Cache", 3.6, true),
        (Caches, "C:\\Users\\you\\AppData\\Local\\npm-cache", 1.6, true),
        (Caches, "C:\\Users\\you\\AppData\\Local\\Temp\\WinGet", 1.2, true),
        (Caches, "C:\\Users\\you\\AppData\\Roaming\\discord\\Cache", 0.9, true),
        (Caches, "C:\\Users\\you\\AppData\\Local\\Google\\Chrome\\User Data\\Default\\Cache", 0.8, true),
        (Caches, "C:\\Users\\you\\AppData\\Local\\pip\\Cache", 0.6, true),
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

/// The largest files of the made-up disk: those in its lists, and some
/// inside its folders.
pub fn demo_largest(drive: &Drive) -> Vec<LargeFile> {
    let file = |category, path: &str, gb: f64| LargeFile { path: PathBuf::from(path), size: (gb * GB) as u64, category };
    let mut files: Vec<LargeFile> =
        entries(drive).into_iter().filter(|(.., dir)| !dir).map(|(category, path, gb, _)| file(category, path, gb)).collect();
    if drive.is_system() {
        files.extend([
            file(Developer, "C:\\Users\\you\\AppData\\Local\\Docker\\wsl\\disk\\docker_data.vhdx", 24.6),
            file(Videos, "C:\\Users\\you\\Videos\\Captures\\Holiday 2024.mp4", 9.4),
            file(Developer, "C:\\Users\\you\\.android\\avd\\Pixel_8.avd\\userdata-qemu.img", 5.2),
            file(Apps, "C:\\Program Files (x86)\\Steam\\steamapps\\common\\Racer\\data.pak", 4.9),
            file(Caches, "C:\\Users\\you\\AppData\\Local\\CapCut\\User Data\\Cache\\preview.bin", 1.3),
        ]);
    } else {
        files.push(file(Videos, "D:\\Recordings\\Stream 2025-01-11.mkv", 31.5));
    }
    files.sort_by_key(|f| std::cmp::Reverse(f.size));
    files
}

/// A made-up scan of three weeks ago, to compare the made-up disk with.
fn demo_before(scan: &ScanSnapshot, drive: &Drive) -> SavedScan {
    let mut before = SavedScan::new(scan, drive.letter, now_ms() - 23 * 24 * 3600 * 1000);
    let grew: &[(CategoryId, &str, u64)] = if drive.is_system() {
        &[
            (Developer, "C:\\Users\\you\\AppData\\Local\\Docker", 8_100_000_000),
            (Videos, "C:\\Users\\you\\Videos\\Captures", 4_300_000_000),
        ]
    } else {
        &[(Videos, "D:\\Recordings", 31_500_000_000)]
    };
    for (category, path, bytes) in grew {
        before.sizes[category.index()] -= bytes;
        before.space.used -= bytes;
        before.items[category.index()].iter_mut().filter(|i| i.path == Path::new(path)).for_each(|i| i.size -= bytes);
    }
    before
}

/// Fills in the made-up disk over a couple of seconds, like a real scan.
pub fn start_demo_scan(layout: &Layout) -> ScanHandle {
    let handle = ScanHandle::new();
    let worker = handle.clone();
    let drive = layout.drive.clone();
    std::thread::spawn(move || {
        let space = demo_space(&drive);
        let all = entries(&drive);
        // As if the last scan had taken just as long, so the progress line has a past to go by.
        let past =
            PastScan { seconds: all.len() as f64 * STEP.as_secs_f64(), bytes: all.iter().map(|(_, _, size, _)| (size * GB) as u64).sum() };
        worker.update(|s| {
            s.space = space;
            s.past = Some(past);
        });
        for (category, path, size, dir) in all {
            if worker.cancelled() {
                return;
            }
            std::thread::sleep(STEP);
            let bytes = (size * GB) as u64;
            worker.update(|s| {
                s.current = path.into();
                s.sizes[category.index()] += bytes;
                s.measured += bytes;
                s.items[category.index()].push(Item { path: PathBuf::from(path), size: bytes, dir });
            });
        }
        worker.update(|s| {
            s.developer = demo_developer(&drive);
            s.largest = demo_largest(&drive);
            let rest = s.unmeasured();
            s.sizes[System.index()] += rest;
            s.before = Some(Arc::new(demo_before(s, &drive)));
            s.current.clear();
            s.phase = Phase::Done;
        });
    });
    handle
}

/// What clearing a category of the demo disk would remove.
pub fn demo_plan(category: CategoryId, layout: &Layout) -> Vec<Item> {
    items_of(&layout.drive, category).into_iter().filter(|i| !layout.kept().touches(&i.path)).collect()
}

fn hash(text: &str) -> f64 {
    let mut h: u32 = 2_166_136_261;
    for unit in text.encode_utf16() {
        h = (h ^ unit as u32).wrapping_mul(16_777_619);
    }
    h as f64 / 4_294_967_296.0
}

/// Names for made-up children. Every pool holds at least one large file: a
/// file never becomes part of a path, so it is never left out for repeating a
/// name above it, and the deepest folders always have something to show.
fn pool(category: CategoryId) -> &'static [&'static str] {
    match category {
        Apps => &["bin", "Resources", "locales", "plugins", "data", "resources.pak", "app.asar"],
        Developer => &["packages", "cache", "lib", "tools", "bin", "index.json", "store.bin"],
        Photos => &["2024", "2023", "RAW", "Edits", "Exports", "IMG_2041.jpg", "Thumbnails"],
        Videos => &["Render Files", "Proxy Media", "Raw Footage", "Exports", "Final.mp4", "Draft 2.mp4"],
        Music => &["Projects", "Samples", "Bounces", "Plugins", "Presets", "mix-final.wav"],
        Caches => &["Cache_Data", "index-v5", "content-v2", "tmp", "blobs", "data_1", "f_000a1c.bin"],
        Trash => &["exports", "renders", "build", "old", "backup.zip", "recording.mp4"],
        System => &["WinSxS", "System32", "Installer", "SoftwareDistribution", "Logs", "MEMORY.DMP"],
        Documents => &["assets", "data", "exports", "old", "Archive.zip", "Screen Recording 2025-01-12 101500.mp4", "notes.md"],
    }
}

/// What well-known folders hold, by the folder's name, so a culprit reads like
/// a real PC (*Steam › steamapps › common*) instead of a name drawn from the
/// category's pool. Each list keeps a large file, like the pools.
fn known(category: CategoryId, folder: &str) -> Option<&'static [&'static str]> {
    let list: &[&str] = match (category, folder.to_lowercase().as_str()) {
        (Apps, "steam") => &["steamapps", "appcache", "depotcache", "logs", "steamui.dll"],
        (Apps, "steamapps") => &["common", "shadercache", "downloading", "workshop", "appmanifest_1091500.acf"],
        (Apps, "common") => &["Cyberpunk 2077", "Baldur's Gate 3", "ELDEN RING", "Hades II", "Counter-Strike 2", "steam_api64.dll"],
        (Apps, "adobe") => {
            &["Adobe Premiere Pro 2025", "Adobe Photoshop 2025", "Adobe After Effects 2025", "Adobe Creative Cloud", "AdobeGenuine.exe"]
        }
        (Apps, "jetbrains") => &["IntelliJIdea2024", "PyCharm2023", "WebStorm2024", "Toolbox", "idea64.exe"],
        (Apps, "programs") => &["Microsoft VS Code", "Obsidian", "Python", "GitHub Desktop", "Notion", "Update.exe"],
        (Apps, "package cache") => &["vcredist_x64", "dotnet-runtime-8", "windowssdk", "vs_setup_bootstrapper", "VC_redist.x64.exe"],
        (Apps, "code") => &["User", "CachedData", "logs", "Backups", "state.vscdb"],
        (Apps, "discord") => &["modules", "Local Storage", "blob_storage", "app.asar"],
        (Developer, "docker") => &["wsl", "log", "run", "settings-store.json"],
        (Developer, "wsl") => &["disk", "main", "install.log"],
        (Developer, "disk") => &["docker_data.vhdx"],
        (Developer, "main") => &["ext4.vhdx"],
        (Developer, "android") => &["Sdk", "emulator.log"],
        (Developer, "sdk") => &["system-images", "platforms", "build-tools", "emulator", "ndk", "platform-tools", "source.properties"],
        (Developer, ".android") => &["avd", "cache", "adbkey", "Pixel_8_API_35.ini"],
        (Developer, "avd") => &["Pixel_8_API_35", "Pixel_6_API_33", "Medium_Tablet_API_34", "hardware-qemu.ini"],
        (Developer, ".rustup") => &["toolchains", "downloads", "tmp", "settings.toml"],
        (Developer, "toolchains") => {
            &["stable-x86_64-pc-windows-msvc", "nightly-x86_64-pc-windows-msvc", "1-82-x86_64-pc-windows-msvc", "rust-std.tar.xz"]
        }
        (Developer, ".cargo") => &["registry", "git", "bin", "config.toml"],
        (Developer, "registry") => &["cache", "src", "index", "crates.tar.gz"],
        (Developer, ".nuget") => &["packages", "v3-cache", "packages.lock.json"],
        (Developer, ".gradle") => &["caches", "wrapper", "daemon", "native", "gradle.properties"],
        (Photos, "camera roll") => &["2024", "2023", "2022", "WhatsApp", "IMG_2041.jpg", "VID_20240611_181502.mp4"],
        (Photos, "lightroom") => &["Lightroom Catalog Previews", "Lightroom Catalog Helper", "Backups", "Lightroom Catalog.lrcat"],
        (Videos, "captures") => &[
            "ELDEN RING 2025-02-11 21-04-33.mp4",
            "Cyberpunk 2077 2024-12-30 22-15-08.mp4",
            "Desktop 2025-01-20 14-02-51.mp4",
            "Teams meeting 2025-03-01.mp4",
        ],
        (Videos, "projects") => &["Wedding Edit", "YouTube Intro", "Travel Vlog", "Render Files", "Final.mp4"],
        (Music, "fl studio") => &["Projects", "Samples", "Recorded", "Presets", "Rendered", "beat-final.flp"],
        (Music, "library") => &["Albums", "Podcasts", "Playlists", "mix-final.wav"],
        (Documents, "code") => &["website", "ml-experiments", "mobile-app", "spacehound", "api", "notes.md"],
        // The made-up projects, and what builds up in them.
        (Documents, "website" | "ml-experiments" | "mobile-app" | "spacehound" | "api") => {
            &["node_modules", "target", ".next", ".venv", ".git", "src", "dataset.parquet", "README.md"]
        }
        (Documents | Developer, "node_modules") => &["@next", "typescript", "@swc", "esbuild", "react-dom", "@img", "sharp.node"],
        (Documents | Developer, "target") => &["debug", "release", "doc", "app.pdb"],
        (Documents | Developer, "debug" | "release") => &["deps", "build", "incremental", "app.exe"],
        (Documents, ".next") => &["cache", "server", "static", "trace"],
        (Documents, ".venv") => &["Lib", "Scripts", "share", "torch_cpu.dll"],
        (Documents, "documents") => &["Work", "School", "Scans", "Taxes 2024", "Report Q4.pdf"],
        (Documents, "xampp") => &["mysql", "htdocs", "apache", "php", "xampp-control.exe"],
        (Documents, "mysql") => &["data", "bin", "backup", "share", "my.ini"],
        (Documents, "htdocs") => &["wordpress", "shop", "dashboard", "index.php"],
        (Documents, "thesis") => &["data", "figures", "drafts", "references", "thesis.pdf"],
        (System, "windows.old") => &["Windows", "Program Files", "Users", "ProgramData", "setupact.log"],
        _ => return None,
    };
    Some(list)
}

/// Kinds of file that are small on a real disk: a notes.md of several GB
/// gives the made-up PC away.
fn is_small_kind(name: &str) -> bool {
    let ext = Path::new(name).extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    matches!(ext.as_str(), "md" | "txt" | "json" | "log" | "ini" | "cfg" | "xml" | "yml" | "yaml" | "toml" | "csv")
}

/// Made-up contents for a demo folder, so opening folders has something to show.
/// No child is named like the folder or any folder above it, so paths never
/// read `target\target`, and the sizes add up to the folder's size.
pub fn demo_children(category: CategoryId, path: &Path, size: u64, depth: usize) -> Vec<Item> {
    let text = path.to_string_lossy();
    let above: Vec<String> = path.components().map(|c| c.as_os_str().to_string_lossy().to_lowercase()).collect();
    let own = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let curated = known(category, &own);
    let names: Vec<&str> = curated.unwrap_or(pool(category)).iter().copied().filter(|n| !above.contains(&n.to_lowercase())).collect();
    // The pools always keep a file, so this only guards a future pool without
    // one: a folder that shows a size must not open empty.
    if names.is_empty() {
        return vec![Item { path: path.join("data.bin"), size, dir: false }];
    }
    // A well-known folder shows all of its usual contents, in their usual
    // order, biggest first; other folders draw a few names from the pool.
    let picked: Vec<&str> = if curated.is_some() {
        names
    } else {
        let count = 4 + (hash(&text) * (names.len() as f64 - 3.0)) as usize;
        let start = (hash(&format!("{text}#")) * names.len() as f64) as usize;
        (0..count.min(names.len())).map(|i| names[(start + i) % names.len()]).collect()
    };
    // In a well-known folder the files beside its folders are the small ones
    // (a steamui.dll of 25 GB gives the made-up PC away); elsewhere it is the small kinds.
    let small_one = |n: &str| if curated.is_some() { n.contains('.') && !n.starts_with('.') } else { is_small_kind(n) };
    // About half the folders have one child holding most of the space, so there are culprits to find.
    let lopsided = hash(&format!("{text}!")) < 0.55;
    let big = picked.iter().position(|n| !small_one(n));
    let weights: Vec<f64> = picked
        .iter()
        .enumerate()
        .map(|(i, n)| (1.0 / (i as f64 + 1.2)) * (0.6 + hash(&format!("{text}{n}"))) * if lopsided && Some(i) == big { 5.0 } else { 1.0 })
        .collect();
    let sum: f64 = weights.iter().sum();
    // Small kinds get a few KB to a few MB, never more than their share; the rest goes to the others.
    let capped: Vec<bool> = picked.iter().map(|n| big.is_some() && small_one(n)).collect();
    let mut sizes: Vec<u64> = picked
        .iter()
        .zip(&weights)
        .zip(&capped)
        .map(|((n, w), &cap)| {
            let small = (4e3 + hash(&format!("{text}{n}~")).powi(3) * 6e6) as u64;
            if cap { ((size as f64 * w / sum) as u64).min(small) } else { 0 }
        })
        .collect();
    let left = size.saturating_sub(sizes.iter().sum::<u64>());
    let rest_weight: f64 = weights.iter().zip(&capped).filter(|(_, cap)| !**cap).map(|(w, _)| w).sum();
    for ((w, cap), s) in weights.iter().zip(&capped).zip(sizes.iter_mut()) {
        if !cap {
            *s = (left as f64 * w / rest_weight) as u64;
        }
    }
    // Rounding leftovers go to the biggest, so the children add up exactly.
    if let Some(top) = (0..sizes.len()).max_by_key(|&i| sizes[i]) {
        let others: u64 = sizes.iter().enumerate().filter(|(i, _)| *i != top).map(|(_, s)| s).sum();
        sizes[top] = size.saturating_sub(others);
    }
    let mut items: Vec<Item> = picked
        .iter()
        .zip(sizes)
        .map(|(n, size)| Item {
            path: path.join(n),
            size,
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paths::name;

    const MB: u64 = 1_000_000;

    /// Every made-up folder, with the depth it is opened at. Children are
    /// folders only below depth 7, so this reaches the deepest ones.
    fn every_folder() -> Vec<(CategoryId, Item, usize)> {
        let mut todo: Vec<(CategoryId, Item, usize)> = Vec::new();
        for drive in demo_drives() {
            for (category, path, size, dir) in entries(&drive) {
                todo.push((category, Item { path: PathBuf::from(path), size: (size * GB) as u64, dir }, 1));
            }
        }
        let mut seen = Vec::new();
        while let Some((category, item, depth)) = todo.pop() {
            if item.dir && depth < 8 {
                for kid in demo_children(category, &item.path, item.size, depth) {
                    todo.push((category, kid, depth + 1));
                }
            }
            seen.push((category, item, depth));
        }
        seen
    }

    #[test]
    fn children_are_believable() {
        let folders = every_folder();
        assert!(folders.len() > 1000, "only {} items", folders.len());
        for (category, item, depth) in folders.iter().filter(|(_, item, _)| item.dir) {
            let kids = demo_children(*category, &item.path, item.size, *depth);
            assert!(!kids.is_empty(), "{}", item.path.display());
            assert_eq!(kids.iter().map(|k| k.size).sum::<u64>(), item.size, "{}", item.path.display());
            let above: Vec<String> = item.path.iter().map(|p| p.to_string_lossy().to_lowercase()).collect();
            for kid in &kids {
                let kid_name = name(&kid.path).to_lowercase();
                assert!(!above.contains(&kid_name), "{} repeats a name above it", kid.path.display());
                assert_ne!(kid_name, "data.bin", "{} ran out of names", item.path.display());
            }
        }
        for (_, item, _) in &folders {
            if is_small_kind(&name(&item.path)) {
                assert!(item.size <= 50 * MB, "{} is {} bytes", item.path.display(), item.size);
            }
        }
    }

    #[test]
    fn culprit_chains_never_repeat_a_name() {
        let mut checked = 0;
        for (category, item, depth) in every_folder().into_iter().filter(|(_, item, depth)| item.dir && *depth < 3) {
            let culprit = demo_culprit(category, &item.path, item.size, depth);
            let mut names: Vec<String> = vec![name(&item.path).to_lowercase()];
            for link in &culprit.chain {
                let link_name = name(&link.path).to_lowercase();
                assert!(!names.contains(&link_name), "{} in the chain of {}", link_name, item.path.display());
                names.push(link_name);
            }
            checked += culprit.chain.len();
        }
        assert!(checked > 50, "only {checked} chain links checked");
    }

    #[test]
    fn the_made_up_pc_has_named_caches_quick_wins_and_disks() {
        let c = &demo_drives()[0];
        let layout = demo_layout(c);
        let caches = items_of(c, Caches);
        let named: Vec<&str> = caches.iter().filter_map(|i| layout.root_name(&i.path)).collect();
        assert_eq!(named, ["CapCut cache", "npm cache", "Discord cache", "Chrome cache", "pip cache"]);
        // The apps' own tests count on the size of the made-up caches.
        assert_eq!(crate::format::gb(caches.iter().map(|i| i.size).sum()), "8.7 GB");
        let wins = demo_developer(c);
        assert!(wins.windows(2).all(|w| w[0].size >= w[1].size), "biggest first");
        let disks = demo_virtual_disks(c);
        assert_eq!(disks.iter().map(|d| d.name.as_str()).collect::<Vec<_>>(), ["Docker Desktop", "Ubuntu"]);
        assert!(demo_virtual_disks(&demo_drives()[1]).is_empty());
        // An app installed in AppData, listed in Apps, with its uninstaller.
        assert!(items_of(c, Apps).iter().any(|i| i.path == Path::new(DEMO_DISCORD)));
        let uninstallers = layout.uninstallers_in(Path::new(DEMO_DISCORD));
        assert_eq!(uninstallers.iter().map(|u| u.name.as_str()).collect::<Vec<_>>(), ["Discord"]);
        assert!(uninstallers[0].command.as_deref().is_some_and(|c| c.ends_with("Update.exe\" --uninstall")));

        // System data explained from the made-up scan.
        let scan = start_demo_scan(&layout).wait();
        let paths = |list: &[DevFolder]| list.iter().map(|f| f.path.clone()).collect::<Vec<_>>();
        assert_eq!(paths(&scan.developer), paths(&wins));
        let parts = crate::system_data::breakdown(&scan, &c.root, &demo_system_facts(c));
        let known: u64 = parts.iter().filter_map(|p| p.size).sum();
        assert_eq!(known, scan.size(System));
        assert!(parts.iter().any(|p| p.name == "Hibernation file"));
    }

    #[test]
    fn same_folder_same_children() {
        let path = Path::new("C:\\Users\\you\\Documents\\code");
        let size = 41_200_000_000;
        let first: Vec<(PathBuf, u64)> = demo_children(Documents, path, size, 1).into_iter().map(|i| (i.path, i.size)).collect();
        let again: Vec<(PathBuf, u64)> = demo_children(Documents, path, size, 1).into_iter().map(|i| (i.path, i.size)).collect();
        assert_eq!(first, again);
    }
}
