//! Quick wins for developers: project folders that rebuild themselves
//! (node_modules, Rust's target, Python environments, build caches), found
//! while the scan measures your files, and the virtual disks of WSL and
//! Docker, which grow and never shrink on their own.

use std::fs;
use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::browse::cannot_remove;
use crate::classify::BUILD_CACHES;
use crate::layout::{Env, Layout};
use crate::paths::name;
use crate::scan::ScanSnapshot;
use crate::sys::{Hive, RegKey, file_bytes};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DevKind {
    /// A JavaScript project's packages.
    NodeModules,
    /// A Rust project's build output.
    RustTarget,
    /// A Python virtual environment.
    PythonEnv,
    /// A tool's build cache (.next, .turbo, .gradle, .vs, .pytest_cache).
    BuildCache,
    /// A .NET, Gradle or CMake project's build output.
    BuildOutput,
}

impl DevKind {
    /// What it is and how it comes back, in the words of the labels.
    pub fn reason(self) -> &'static str {
        match self {
            DevKind::NodeModules => "rebuilds with npm install",
            DevKind::RustTarget => "build output · rebuilds with cargo build",
            DevKind::PythonEnv => "python environment · recreate with pip install",
            DevKind::BuildCache => "build cache · rebuilds itself",
            DevKind::BuildOutput => "build output · rebuilds from source",
        }
    }
}

/// One project folder that rebuilds.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct DevFolder {
    pub path: PathBuf,
    pub size: u64,
    /// The newest change inside, in milliseconds since 1970: a node_modules
    /// untouched for a year belongs to a project nobody works on.
    pub newest: Option<i64>,
    pub kind: DevKind,
}

/// Files that mark a folder as a JavaScript project you work on, rather than
/// an app's or an editor extension's bundled code.
const JS_PROJECT: &[&str] = &["package-lock.json", "yarn.lock", "pnpm-lock.yaml", "bun.lockb", "bun.lock", "npm-shrinkwrap.json", ".git"];

/// What a folder is, when it is a project folder that rebuilds. Goes by its
/// name first, so folders with other names cost nothing, then checks the
/// files that prove it: package.json beside node_modules, Cargo.toml beside a
/// target holding Cargo's CACHEDIR.TAG, pyvenv.cfg inside an environment.
pub fn kind_of(folder: &Path) -> Option<DevKind> {
    let file_name = folder.file_name()?.to_str()?;
    let lower = file_name.to_ascii_lowercase();
    let parent = folder.parent()?;
    let has = |dir: &Path, file: &str| dir.join(file).exists();
    match lower.as_str() {
        "node_modules" => (has(parent, "package.json") && is_js_project(parent)).then_some(DevKind::NodeModules),
        "target" => {
            (has(parent, "Cargo.toml") && (has(folder, "CACHEDIR.TAG") || has(folder, ".rustc_info.json"))).then_some(DevKind::RustTarget)
        }
        ".venv" | "venv" | "env" | ".env" | "virtualenv" => has(folder, "pyvenv.cfg").then_some(DevKind::PythonEnv),
        "obj" => has(folder, "project.assets.json").then_some(DevKind::BuildOutput),
        "build" => (has(folder, "CMakeCache.txt")
            || ["build.gradle", "build.gradle.kts", "settings.gradle", "settings.gradle.kts", "pubspec.yaml"]
                .iter()
                .any(|f| has(parent, f)))
        .then_some(DevKind::BuildOutput),
        // One __pycache__ per source folder, each tiny: listing them would bury the real wins.
        "__pycache__" => None,
        _ if BUILD_CACHES.contains(&lower.as_str()) => Some(DevKind::BuildCache),
        _ => None,
    }
}

/// True when the folder, or one of the three above it (a workspace package
/// inside a monorepo), has a lockfile or a git repository.
fn is_js_project(folder: &Path) -> bool {
    folder.ancestors().take(4).any(|dir| JS_PROJECT.iter().any(|f| dir.join(f).exists()))
}

/// The developer folders the scan found that may be removed, biggest first.
/// Folders gone since, or that spacehound refuses (inside an app, a managed
/// or sealed folder, reached through a link), are left out.
pub fn quick_wins(scan: &ScanSnapshot, layout: &Layout) -> Vec<DevFolder> {
    let mut wins: Vec<DevFolder> = scan
        .developer
        .iter()
        .filter(|f| fs::symlink_metadata(&f.path).is_ok_and(|md| md.is_dir()) && cannot_remove(&f.path, layout).is_none())
        .cloned()
        .collect();
    wins.sort_by_key(|f| std::cmp::Reverse(f.size));
    wins
}

// ---- virtual disks ------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum DiskKind {
    /// A WSL Linux distribution's disk.
    Wsl,
    /// Docker Desktop's disk of images, containers and volumes.
    Docker,
}

/// A virtual disk file. It grows as Linux or Docker writes, and keeps its
/// size after files inside are deleted: deleting inside frees nothing on
/// Windows until the disk is compacted.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct VirtualDisk {
    /// "Ubuntu", "Docker Desktop".
    pub name: String,
    pub path: PathBuf,
    pub size: u64,
    pub kind: DiskKind,
    /// How to give the space back, step by step. Nothing is run for you.
    pub steps: Vec<String>,
}

/// The steps to shrink a disk: free space inside first, then compact the file.
pub fn shrink_steps(kind: DiskKind, name: &str, path: &Path) -> Vec<String> {
    let compact = format!(
        "Compact the file in an administrator terminal: diskpart, then select vdisk file=\"{}\", attach vdisk readonly, compact vdisk, detach vdisk.",
        path.display()
    );
    match kind {
        DiskKind::Wsl => vec![
            format!("Delete what you no longer need inside {name}: deleting there does not shrink the disk by itself."),
            "Run wsl --shutdown so the disk is not in use.".into(),
            format!("On WSL 2.0 or later, wsl --manage {name} --set-sparse true gives space back on its own from then on."),
            compact,
            format!("To remove {name} and its disk for good: wsl --unregister {name}."),
        ],
        DiskKind::Docker => vec![
            "Run docker system prune to remove stopped containers, unused networks, dangling images and build cache; add -a for every unused image.".into(),
            "Quit Docker Desktop, then run wsl --shutdown so the disk is not in use.".into(),
            compact,
            "Docker Desktop › Troubleshoot › Clean / Purge data empties it completely.".into(),
        ],
    }
}

/// The WSL and Docker disks on this PC, biggest first. Read only.
pub fn virtual_disks(env: &Env) -> Vec<VirtualDisk> {
    let mut found: Vec<(String, PathBuf, DiskKind)> = Vec::new();
    // Every WSL distribution, wherever it was installed or imported.
    if let Some(lxss) = RegKey::open(Hive::CurrentUser, r"Software\Microsoft\Windows\CurrentVersion\Lxss") {
        for id in lxss.subkeys() {
            let Some(distro) = lxss.open_in(&id) else { continue };
            let (Some(base), Some(name)) = (distro.string("BasePath"), distro.string("DistributionName")) else { continue };
            let file = distro.string("VhdFileName").unwrap_or_else(|| "ext4.vhdx".into());
            let base = base.strip_prefix(r"\\?\").unwrap_or(&base).to_string();
            found.push((name, PathBuf::from(base).join(file), DiskKind::Wsl));
        }
    }
    // Store distributions keep it in their package; WSL 2 installs in AppData\Local\wsl.
    for folder in [env.local.join("Packages"), env.local.join("wsl")] {
        let Ok(entries) = fs::read_dir(&folder) else { continue };
        for entry in entries.flatten() {
            for disk in [entry.path().join("LocalState").join("ext4.vhdx"), entry.path().join("ext4.vhdx")] {
                found.push((distro_name(&entry.path()), disk, DiskKind::Wsl));
            }
        }
    }
    let docker = env.local.join("Docker").join("wsl");
    for disk in [docker.join("disk").join("docker_data.vhdx"), docker.join("main").join("ext4.vhdx"), docker.join("data").join("ext4.vhdx")]
    {
        found.push(("Docker Desktop".into(), disk, DiskKind::Docker));
    }
    disks_from(found)
}

/// "CanonicalGroupLimited.Ubuntu22.04LTS_79rhkp1fndgsc" → "Ubuntu22.04LTS".
fn distro_name(folder: &Path) -> String {
    let folder = name(folder);
    let family = folder.split('_').next().unwrap_or(&folder);
    family.split_once('.').map(|(_, product)| product).filter(|p| !p.is_empty()).unwrap_or(family).to_string()
}

/// The files that exist, once each, with their size and steps, biggest first.
pub fn disks_from(found: Vec<(String, PathBuf, DiskKind)>) -> Vec<VirtualDisk> {
    let mut disks: Vec<VirtualDisk> = Vec::new();
    for (name, path, kind) in found {
        let Ok(md) = fs::metadata(&path) else { continue };
        if !md.is_file() || disks.iter().any(|d| crate::paths::key(&d.path) == crate::paths::key(&path)) {
            continue;
        }
        let steps = shrink_steps(kind, &name, &path);
        disks.push(VirtualDisk { name, size: file_bytes(&md), path, kind, steps });
    }
    disks.sort_by_key(|d| std::cmp::Reverse(d.size));
    disks
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::categories::CategoryId;
    use crate::layout::Root;
    use crate::scan::Phase;
    use crate::test_util::{layout, set_age, temp_folder};

    fn write(path: &Path, bytes: usize) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, vec![0u8; bytes]).unwrap();
    }

    #[test]
    fn knows_project_folders_by_what_is_in_them() {
        let base = temp_folder("dev-kinds");
        let web = base.join("web");
        write(&web.join("package.json"), 2);
        write(&web.join("package-lock.json"), 2);
        write(&web.join("node_modules\\left-pad\\index.js"), 10);
        // An app's bundled code: package.json, but no lockfile and no git.
        write(&base.join("app\\resources\\app\\package.json"), 2);
        write(&base.join("app\\resources\\app\\node_modules\\x.js"), 10);
        write(&base.join("rust\\Cargo.toml"), 2);
        write(&base.join("rust\\target\\CACHEDIR.TAG"), 2);
        write(&base.join("game\\target\\level1.dat"), 2);
        write(&base.join("py\\.venv\\pyvenv.cfg"), 2);
        write(&base.join("py\\env\\notes.txt"), 2);
        write(&base.join("site\\.next\\cache\\x"), 2);
        write(&base.join("dotnet\\obj\\project.assets.json"), 2);
        write(&base.join("android\\build.gradle"), 2);
        write(&base.join("android\\build\\outputs\\a.apk"), 2);
        write(&base.join("docs\\build\\index.html"), 2);
        write(&base.join("py\\__pycache__\\a.pyc"), 2);
        let kind = |p: &str| kind_of(&base.join(p));
        assert_eq!(kind("web\\node_modules"), Some(DevKind::NodeModules));
        assert_eq!(kind("app\\resources\\app\\node_modules"), None);
        assert_eq!(kind("rust\\target"), Some(DevKind::RustTarget));
        assert_eq!(kind("game\\target"), None);
        assert_eq!(kind("py\\.venv"), Some(DevKind::PythonEnv));
        assert_eq!(kind("py\\env"), None);
        assert_eq!(kind("site\\.next"), Some(DevKind::BuildCache));
        assert_eq!(kind("dotnet\\obj"), Some(DevKind::BuildOutput));
        assert_eq!(kind("android\\build"), Some(DevKind::BuildOutput));
        assert_eq!(kind("docs\\build"), None);
        assert_eq!(kind("py\\__pycache__"), None);
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn the_scan_finds_them_biggest_first() {
        let base = temp_folder("dev-scan");
        let docs = base.join("docs");
        let tools = base.join("tools");
        for (project, bytes) in [("small", 1_000), ("big", 9_000)] {
            write(&docs.join(project).join("package.json"), 2);
            write(&docs.join(project).join("yarn.lock"), 2);
            write(&docs.join(project).join("node_modules\\pkg\\index.js"), bytes);
            // Nested packages are part of the outer node_modules.
            write(&docs.join(project).join("node_modules\\pkg\\node_modules\\dep\\package.json"), 5);
        }
        let old = set_age(&docs.join("big\\node_modules\\pkg\\index.js"), 400);
        set_age(&docs.join("big\\node_modules\\pkg\\node_modules\\dep\\package.json"), 400);
        for dir in ["big\\node_modules\\pkg\\node_modules\\dep", "big\\node_modules\\pkg\\node_modules", "big\\node_modules\\pkg"] {
            set_age(&docs.join(dir), 400);
        }
        // Tools are not your projects, even when they look like one.
        write(&tools.join("ext\\package.json"), 2);
        write(&tools.join("ext\\package-lock.json"), 2);
        write(&tools.join("ext\\node_modules\\x.js"), 50_000);
        let l =
            layout(&base, vec![Root::new(docs.clone(), CategoryId::Documents), Root::new(tools.clone(), CategoryId::Developer)], vec![]);
        let scan = crate::scan::start_scan(&l).wait();
        assert_eq!(scan.phase, Phase::Done);
        let wins = quick_wins(&scan, &l);
        let found: Vec<(PathBuf, u64)> = wins.iter().map(|w| (w.path.clone(), w.size)).collect();
        assert_eq!(found, vec![(docs.join("big\\node_modules"), 9_005), (docs.join("small\\node_modules"), 1_005)]);
        // Dated by what is inside, not by when node_modules itself was made.
        assert!(wins[0].newest.is_some_and(|n| (n - old).abs() < 60_000), "{:?} vs {old}", wins[0].newest);
        assert_eq!(wins[0].kind.reason(), "rebuilds with npm install");

        // Gone since the scan: left out.
        fs::remove_dir_all(docs.join("small\\node_modules")).unwrap();
        assert_eq!(quick_wins(&scan, &l).len(), 1);
        crate::browse::forget_sizes(&base);
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn lists_virtual_disks_with_steps() {
        let base = temp_folder("vdisks");
        write(&base.join("Ubuntu\\ext4.vhdx"), 4_000);
        write(&base.join("docker\\docker_data.vhdx"), 9_000);
        let found = vec![
            ("Ubuntu".into(), base.join("Ubuntu\\ext4.vhdx"), DiskKind::Wsl),
            ("Ubuntu".into(), base.join("ubuntu\\EXT4.vhdx"), DiskKind::Wsl),
            ("Missing".into(), base.join("missing\\ext4.vhdx"), DiskKind::Wsl),
            ("Docker Desktop".into(), base.join("docker\\docker_data.vhdx"), DiskKind::Docker),
        ];
        let disks = disks_from(found);
        assert_eq!(disks.iter().map(|d| (d.name.as_str(), d.size)).collect::<Vec<_>>(), [("Docker Desktop", 9_000), ("Ubuntu", 4_000)]);
        assert!(disks[1].steps.iter().any(|s| s == "Run wsl --shutdown so the disk is not in use."));
        assert!(disks[1].steps.iter().any(|s| s.contains("wsl --unregister Ubuntu")));
        assert!(disks[0].steps[0].starts_with("Run docker system prune"));
        assert_eq!(distro_name(Path::new("C:\\x\\CanonicalGroupLimited.Ubuntu22.04LTS_79rhkp1fndgsc")), "Ubuntu22.04LTS");
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn reading_this_pcs_virtual_disks_does_not_fail() {
        for disk in virtual_disks(&Env::current()) {
            assert!(disk.path.is_absolute() && !disk.steps.is_empty(), "{}", disk.path.display());
        }
    }
}
