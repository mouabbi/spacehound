//! Which folders count toward which category on a drive, which ones are left
//! alone, and which ones must never be removed.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use crate::categories::CategoryId::{self, *};
use crate::drives::Drive;
use crate::paths::{at_or_inside, inside, key};
use crate::recycle;

#[derive(Clone, Debug)]
pub struct Root {
    pub path: PathBuf,
    pub category: CategoryId,
    /// Category for the dot-folders directly inside this root, when it differs.
    pub hidden: Option<CategoryId>,
}

impl Root {
    pub fn new(path: PathBuf, category: CategoryId) -> Root {
        Root { path, category, hidden: None }
    }
}

/// The folders Windows keeps for this account.
#[derive(Clone, Debug)]
pub struct Env {
    pub home: PathBuf,
    pub local: PathBuf,
    pub roaming: PathBuf,
    pub program_files: PathBuf,
    pub program_files_x86: PathBuf,
    pub program_data: PathBuf,
}

fn env_dir(name: &str, fallback: impl FnOnce() -> PathBuf) -> PathBuf {
    std::env::var_os(name).map(PathBuf::from).filter(|p| !p.as_os_str().is_empty()).unwrap_or_else(fallback)
}

impl Env {
    pub fn current() -> Env {
        let drive = format!("{}:\\", crate::drives::system_letter());
        let home = env_dir("USERPROFILE", || PathBuf::from(&drive).join("Users").join("Default"));
        let local = env_dir("LOCALAPPDATA", || home.join("AppData").join("Local"));
        let roaming = env_dir("APPDATA", || home.join("AppData").join("Roaming"));
        Env {
            program_files: env_dir("ProgramFiles", || PathBuf::from(&drive).join("Program Files")),
            program_files_x86: env_dir("ProgramFiles(x86)", || PathBuf::from(&drive).join("Program Files (x86)")),
            program_data: env_dir("ProgramData", || PathBuf::from(&drive).join("ProgramData")),
            home,
            local,
            roaming,
        }
    }
}

/// The home folder.
pub fn home_dir() -> PathBuf {
    Env::current().home
}

#[derive(Clone, Debug)]
pub struct Layout {
    pub drive: Drive,
    pub home: PathBuf,
    /// Folders the scan measures and the category each counts toward. A root
    /// inside another root is measured on its own and left out of the outer one.
    pub roots: Vec<Root>,
    /// Why nothing on this drive may be removed, when that is the case.
    pub look_only: Option<String>,
    root_keys: HashSet<String>,
    drive_key: String,
    users_key: String,
    home_key: String,
    trash_keys: Vec<String>,
    skip_keys: Vec<String>,
    protected: HashSet<String>,
    managed: Vec<(String, &'static str)>,
}

pub struct LayoutParts {
    pub drive: Drive,
    pub home: PathBuf,
    pub roots: Vec<Root>,
    pub look_only: Option<String>,
    pub skip: Vec<PathBuf>,
    pub protected: Vec<PathBuf>,
    pub managed: Vec<(PathBuf, &'static str)>,
}

impl Layout {
    pub fn new(parts: LayoutParts) -> Layout {
        let LayoutParts { drive, home, mut roots, look_only, skip, protected, managed } = parts;
        let mut seen = HashSet::new();
        roots.retain(|r| seen.insert(key(&r.path)));
        let root_keys: HashSet<String> = roots.iter().map(|r| key(&r.path)).collect();
        let drive_key = key(&drive.root);
        let mut protected: HashSet<String> = protected.iter().map(|p| key(p)).collect();
        protected.extend(root_keys.iter().cloned());
        protected.insert(drive_key.clone());
        protected.insert(key(&home));
        Layout {
            users_key: key(&drive.root.join("Users")),
            home_key: key(&home),
            trash_keys: roots.iter().filter(|r| r.category == Trash).map(|r| key(&r.path)).collect(),
            skip_keys: skip.iter().map(|p| key(p)).collect(),
            managed: managed.iter().map(|(p, why)| (key(p), *why)).collect(),
            protected,
            root_keys,
            drive_key,
            drive,
            home,
            roots,
            look_only,
        }
    }

    pub fn is_root(&self, path_key: &str) -> bool {
        self.root_keys.contains(path_key)
    }

    /// True when another root lies somewhere inside this folder.
    pub fn holds_root(&self, path_key: &str) -> bool {
        self.root_keys.iter().any(|r| inside(r, path_key))
    }

    pub fn skip(&self, path_key: &str) -> bool {
        self.skip_keys.iter().any(|s| at_or_inside(path_key, s))
    }

    pub fn is_trash_root(&self, path_key: &str) -> bool {
        self.trash_keys.iter().any(|t| t == path_key)
    }

    /// Which category an entry inside the folder `parent` (a key) counts
    /// toward. None leaves it out of the scan; its space then shows up as
    /// System data, because the drive still reports it as used.
    pub fn place(&self, parent: &str, name: &str, inherited: CategoryId, hidden: Option<CategoryId>) -> Option<CategoryId> {
        let lower = name.to_lowercase();
        if self.is_trash_root(parent) {
            // $I records and desktop.ini describe the bin; only $R items are things you deleted.
            return if lower.starts_with("$i") || lower == "desktop.ini" { None } else { Some(Trash) };
        }
        if parent == self.drive_key {
            match lower.as_str() {
                "$recycle.bin" | "system volume information" | "recovery" | "$winreagent" | "$sysreset" | "config.msi"
                | "documents and settings" | "msocache" | "onedrivetemp" => return None,
                "windows" if self.drive.is_system() => return None,
                "pagefile.sys" | "hiberfil.sys" | "swapfile.sys" | "dumpstack.log" | "dumpstack.log.tmp" | "windows.old"
                | "$windows.~bt" | "$windows.~ws" | "$getcurrent" => return Some(System),
                "program files" | "program files (x86)" | "steamlibrary" | "steam" | "games" | "epic games" | "xboxgames"
                | "gog games" | "riot games" => return Some(Apps),
                _ => {}
            }
        }
        if parent == self.users_key {
            // Other accounts on this PC.
            return match lower.as_str() {
                "default" | "default user" | "all users" | "desktop.ini" => None,
                _ => Some(System),
            };
        }
        if parent == self.home_key && lower.starts_with("ntuser") {
            return Some(System);
        }
        if let Some(hidden) = hidden {
            if name.starts_with('.') {
                return Some(hidden);
            }
        }
        Some(inherited)
    }

    /// Folders whose removal would break Windows or this account, whatever is inside.
    pub fn is_protected(&self, path_key: &str) -> bool {
        self.protected.contains(path_key)
    }

    /// Why everything inside a folder must be left to the tool that owns it.
    pub fn managed_by(&self, path_key: &str) -> Option<&'static str> {
        self.managed.iter().find(|(dir, _)| inside(path_key, dir)).map(|(_, why)| *why)
    }

    /// True for a path inside one of the folders the scan looks at.
    pub fn is_known(&self, path_key: &str) -> bool {
        self.root_keys.iter().any(|r| inside(path_key, r))
    }

    pub fn roots_of(&self, category: CategoryId) -> impl Iterator<Item = &Root> {
        self.roots.iter().filter(move |r| r.category == category)
    }

    /// True for a path strictly inside one of the category's own folders.
    pub fn inside_category(&self, category: CategoryId, path: &Path) -> bool {
        let target = key(path);
        self.roots_of(category).any(|root| inside(&target, &key(&root.path)))
    }
}

/// How to measure a drive.
pub fn layout_for(drive: &Drive) -> Layout {
    let env = Env::current();
    let home = env.home.clone();
    let mut roots = Vec::new();
    let mut skip = Vec::new();
    let mut protected = Vec::new();
    let mut managed: Vec<(PathBuf, &'static str)> = Vec::new();

    if drive.is_system() {
        let h = |p: &str| env.home.join(p);
        let l = |p: &str| env.local.join(p);
        let a = |p: &str| env.roaming.join(p);
        let r = Root::new;

        roots.extend([
            r(env.program_files.clone(), Apps),
            r(env.program_files_x86.clone(), Apps),
            r(env.program_data.clone(), Apps),
            r(l("Programs"), Apps),
            r(env.local.clone(), Apps),
            r(env.roaming.clone(), Apps),
            r(h("AppData\\LocalLow"), Apps),
            r(h(".cargo"), Developer),
            r(h(".rustup"), Developer),
            r(h(".nuget"), Developer),
            r(h(".gradle"), Developer),
            r(h(".m2"), Developer),
            r(h(".android"), Developer),
            r(h(".vscode"), Developer),
            r(h(".docker"), Developer),
            r(h(".bun"), Developer),
            r(h(".ollama"), Developer),
            r(h("go"), Developer),
            r(h("scoop"), Developer),
            r(l("Android"), Developer),
            r(l("Docker"), Developer),
            r(l("pnpm"), Developer),
            r(a("npm"), Developer),
            r(h("Pictures"), Photos),
            r(h("Videos"), Videos),
            r(h("Music"), Music),
            r(h("Documents"), Documents),
            r(h("Desktop"), Documents),
            r(h("Downloads"), Documents),
            r(h("OneDrive"), Documents),
            r(drive.root.join("Users\\Public"), Documents),
            // The rest of the home folder: project folders count as your
            // files, dot-folders (~\.vscode-server, ~\.conda, ...) as developer tooling.
            Root { path: home.clone(), category: Documents, hidden: Some(Developer) },
            // Folders at the top of the drive (C:\xampp, C:\Games, ...).
            r(drive.root.clone(), Documents),
            r(l("Temp"), Caches),
            r(l("npm-cache"), Caches),
            r(l("pip\\Cache"), Caches),
            r(l("Yarn\\Cache"), Caches),
            r(l("go-build"), Caches),
            r(l("CrashDumps"), Caches),
            r(l("D3DSCache"), Caches),
            r(l("NVIDIA\\DXCache"), Caches),
            r(l("NVIDIA\\GLCache"), Caches),
            r(l("Microsoft\\Windows\\INetCache"), Caches),
            r(l("Google\\Chrome\\User Data\\Default\\Cache"), Caches),
            r(l("Google\\Chrome\\User Data\\Default\\Code Cache"), Caches),
            r(l("Microsoft\\Edge\\User Data\\Default\\Cache"), Caches),
            r(l("Microsoft\\Edge\\User Data\\Default\\Code Cache"), Caches),
            r(l("BraveSoftware\\Brave-Browser\\User Data\\Default\\Cache"), Caches),
            r(a("Code\\Cache"), Caches),
            r(a("Code\\CachedData"), Caches),
            r(h(".cache"), Caches),
            r(h(".gradle\\caches"), Caches),
            r(h(".cargo\\registry\\cache"), Caches),
        ]);

        skip.extend([
            // Store apps: only Windows may read it. Counts as System data.
            env.program_files.join("WindowsApps"),
            // Links to Store apps, not files.
            l("Microsoft\\WindowsApps"),
        ]);

        protected.extend([
            drive.root.join("Users"),
            h("AppData"),
            l("Microsoft"),
            a("Microsoft"),
            l("Packages"),
            env.program_data.join("Microsoft"),
            l("Google\\Chrome\\User Data"),
            l("Microsoft\\Edge\\User Data"),
            l("BraveSoftware\\Brave-Browser\\User Data"),
            a("Mozilla"),
            l("Mozilla"),
            h(".ssh"),
            h(".gnupg"),
        ]);

        const PROGRAM: &str = "Installed program · uninstall it in Settings › Apps.";
        managed.extend([
            (drive.root.join("Windows"), "Windows manages this."),
            (env.program_files.clone(), PROGRAM),
            (env.program_files_x86.clone(), PROGRAM),
            (l("Programs"), PROGRAM),
            (env.program_data.join("Microsoft"), "Windows manages this."),
            (l("Microsoft\\WindowsApps"), "Windows manages this."),
            (l("Packages"), "Store app data · reset or uninstall the app in Settings › Apps."),
            (l("Docker\\wsl"), "Docker's disk · shrink it with docker system prune."),
            (h("scoop\\apps"), "Scoop manages this · use scoop uninstall."),
            (h(".rustup\\toolchains"), "rustup manages this · use rustup toolchain uninstall."),
        ]);
    } else {
        roots.push(Root::new(drive.root.clone(), Documents));
    }

    if let Some(bin) = recycle::bin_folder(&drive.root) {
        roots.push(Root::new(bin, Trash));
    }
    roots.retain(|r| r.path.exists());

    let look_only = if drive.read_only {
        Some("read-only drive · nothing on it can be removed".to_string())
    } else if !drive.is_system() && drive.root.join("Windows\\System32").exists() {
        Some("another windows install · clean it up from that windows".to_string())
    } else {
        None
    };

    Layout::new(LayoutParts { drive: drive.clone(), home, roots, look_only, skip, protected, managed })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::drives::DriveKind;

    fn layout() -> Layout {
        let drive = Drive::new('C', "Windows", "NTFS", DriveKind::System);
        let home = PathBuf::from("C:\\Users\\mo");
        Layout::new(LayoutParts {
            roots: vec![
                Root { path: home.clone(), category: Documents, hidden: Some(Developer) },
                Root::new(home.join("Downloads"), Documents),
                Root::new(PathBuf::from("C:\\"), Documents),
                Root::new(PathBuf::from("C:\\$Recycle.Bin\\S-1-5-21-1"), Trash),
            ],
            drive,
            home,
            look_only: None,
            skip: vec![],
            protected: vec![],
            managed: vec![(PathBuf::from("C:\\Program Files"), "program")],
        })
    }

    #[test]
    fn places_entries() {
        let l = layout();
        assert_eq!(l.place("c:\\", "Windows", Documents, None), None);
        assert_eq!(l.place("c:\\", "pagefile.sys", Documents, None), Some(System));
        assert_eq!(l.place("c:\\", "xampp", Documents, None), Some(Documents));
        assert_eq!(l.place("c:\\users", "other", Documents, None), Some(System));
        assert_eq!(l.place("c:\\users\\mo", ".conda", Documents, Some(Developer)), Some(Developer));
        assert_eq!(l.place("c:\\$recycle.bin\\s-1-5-21-1", "$IABC.txt", Trash, None), None);
        assert_eq!(l.place("c:\\$recycle.bin\\s-1-5-21-1", "$RABC.txt", Trash, None), Some(Trash));
    }

    #[test]
    fn knows_roots_and_protection() {
        let l = layout();
        assert!(l.holds_root("c:\\users"));
        assert!(l.is_protected("c:\\users\\mo\\downloads"));
        assert!(!l.is_protected("c:\\users\\mo\\downloads\\setup.exe"));
        assert_eq!(l.managed_by("c:\\program files\\app"), Some("program"));
        assert_eq!(l.managed_by("c:\\program files"), None);
        assert!(l.inside_category(Trash, Path::new("C:\\$Recycle.Bin\\S-1-5-21-1\\$RABC")));
    }
}
