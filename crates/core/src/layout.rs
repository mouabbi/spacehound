//! Which folders count toward which category on a drive, which ones are left
//! alone, and which ones must never be removed.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::appcaches;
use crate::apps::{self, InstalledApp, InstalledApps, Uninstaller};
use crate::categories::CategoryId::{self, *};
use crate::drives::Drive;
use crate::kept::Kept;
use crate::paths::{at_or_inside, inside, key};
use crate::recycle;
use crate::sys::is_link_path;
use crate::t;

/// Folders at the top of any drive that installers and the Store own. The
/// first two hold installed programs, the rest Store apps.
pub const DRIVE_MANAGED: [&str; 5] = ["Program Files", "Program Files (x86)", "WindowsApps", "ModifiableWindowsApps", "WpSystem"];
// Managed folders keep the id of why they are left alone, not its words:
// [`Layout::managed_by`] says it in the language shown at the time.
const PROGRAM: &str = "refuse.program";
const STORE: &str = "refuse.store";
const WINDOWS: &str = "refuse.windows";

#[derive(Clone, Debug)]
pub struct Root {
    pub path: PathBuf,
    pub category: CategoryId,
    /// Category for the dot-folders directly inside this root, when it differs.
    pub hidden: Option<CategoryId>,
    /// What the folder is, e.g. "CapCut cache". A named root is measured and
    /// listed as one item under this name: what is inside a cache (`data_1`,
    /// `Cache_Data`, `js`) means nothing to anyone. Unnamed roots list what is
    /// directly inside them instead.
    pub name: Option<String>,
}

impl Root {
    pub fn new(path: PathBuf, category: CategoryId) -> Root {
        Root { path, category, hidden: None, name: None }
    }

    /// A root listed as one item called `name`. See [`Root::name`].
    pub fn named(path: PathBuf, category: CategoryId, name: impl Into<String>) -> Root {
        Root { path, category, hidden: None, name: Some(name.into()) }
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
    /// Pictures, Documents, Downloads, ...: where Windows keeps them for this
    /// account, which may be outside the home folder.
    pub folders: UserFolders,
}

/// The account's own folders, as Windows knows them. OneDrive backup moves
/// them to `~\OneDrive\Documents` and the like, and anyone may move one to
/// another drive (`D:\Downloads`) from its Properties › Location.
#[derive(Clone, Debug)]
pub struct UserFolders {
    pub pictures: PathBuf,
    pub videos: PathBuf,
    pub music: PathBuf,
    pub documents: PathBuf,
    pub desktop: PathBuf,
    pub downloads: PathBuf,
}

impl UserFolders {
    /// Where they are when nobody moved them: directly in the home folder.
    pub fn under(home: &Path) -> UserFolders {
        UserFolders {
            pictures: home.join("Pictures"),
            videos: home.join("Videos"),
            music: home.join("Music"),
            documents: home.join("Documents"),
            desktop: home.join("Desktop"),
            downloads: home.join("Downloads"),
        }
    }

    /// Where Windows says they are (its known folders), each falling back
    /// to the home folder when Windows does not say.
    pub fn current(home: &Path) -> UserFolders {
        let at = |guid: &str, fallback: PathBuf| crate::sys::known_folder(guid).unwrap_or(fallback);
        let usual = UserFolders::under(home);
        UserFolders {
            pictures: at("{33E28130-4E1E-4676-835A-98395C3BC3BB}", usual.pictures),
            videos: at("{18989B1D-99B5-455B-841C-AB7C74E4DDFC}", usual.videos),
            music: at("{4BD8D571-6D19-48D3-BE97-422220080E43}", usual.music),
            documents: at("{FDD39AD0-238F-46AF-ADB4-6C85480369C7}", usual.documents),
            desktop: at("{B4BFCC3A-DB2C-424C-B029-7FE99A87C641}", usual.desktop),
            downloads: at("{374DE290-123F-4565-9164-39C4925E467B}", usual.downloads),
        }
    }

    /// Each folder as a root of its category.
    fn roots(&self) -> [Root; 6] {
        [
            Root::new(self.pictures.clone(), Photos),
            Root::new(self.videos.clone(), Videos),
            Root::new(self.music.clone(), Music),
            Root::new(self.documents.clone(), Documents),
            Root::new(self.desktop.clone(), Documents),
            Root::new(self.downloads.clone(), Documents),
        ]
    }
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
            folders: UserFolders::current(&home),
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
    /// Roots listed as one item. See [`Root::name`].
    named_keys: HashSet<String>,
    drive_key: String,
    users_key: String,
    home_key: String,
    trash_keys: Vec<String>,
    skip_keys: Vec<String>,
    protected: HashSet<String>,
    /// Protected folders Windows or this account needs, roots or not.
    needed_keys: Vec<String>,
    /// Protected folders whose contents are off-limits too. See [`Layout::seal`].
    sealed_keys: Vec<String>,
    managed: Vec<(String, &'static str)>,
    /// Roots with a junction or link somewhere above them.
    linked_keys: Vec<String>,
    /// Programs installed on this PC: their folders are not removed whole.
    apps: Arc<InstalledApps>,
    /// True when finished scans are timed for the next one's progress line.
    remember_scans: bool,
    /// What the person asked to always keep.
    kept: Kept,
}

#[derive(Clone)]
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
        let named_keys = roots.iter().filter(|r| r.name.is_some()).map(|r| key(&r.path)).collect();
        let drive_key = key(&drive.root);
        let mut needed: Vec<String> = protected.iter().map(|p| key(p)).collect();
        needed.extend([drive_key.clone(), key(&home)]);
        let mut protected: HashSet<String> = needed.iter().cloned().collect();
        protected.extend(root_keys.iter().cloned());
        Layout {
            needed_keys: needed,
            sealed_keys: Vec::new(),
            users_key: key(&drive.root.join("Users")),
            home_key: key(&home),
            trash_keys: roots.iter().filter(|r| r.category == Trash).map(|r| key(&r.path)).collect(),
            skip_keys: skip.iter().map(|p| key(p)).collect(),
            managed: managed.iter().map(|(p, why)| (key(p), *why)).collect(),
            linked_keys: roots.iter().filter(|r| r.path.ancestors().skip(1).any(is_link_path)).map(|r| key(&r.path)).collect(),
            protected,
            root_keys,
            named_keys,
            drive_key,
            drive,
            home,
            roots,
            look_only,
            apps: Arc::default(),
            remember_scans: false,
            kept: Kept::default(),
        }
    }

    /// The installed apps whose folders this layout refuses to remove whole.
    pub fn with_apps(mut self, apps: Arc<InstalledApps>) -> Layout {
        self.apps = apps;
        self
    }

    /// What the person asked to always keep, refused like a protected folder.
    pub fn with_kept(mut self, kept: Kept) -> Layout {
        self.kept = kept;
        self
    }

    pub fn kept(&self) -> &Kept {
        &self.kept
    }

    /// To put something on the list, or take it off.
    pub fn kept_mut(&mut self) -> &mut Kept {
        &mut self.kept
    }

    /// This layout with the list of what to keep read again, for right before
    /// something is removed: the other app may have added to it.
    pub fn with_kept_now(&self) -> Layout {
        self.clone().with_kept(self.kept.again())
    }

    /// True when the folder is an installed app's folder or holds one.
    pub fn holds_app(&self, path_key: &str) -> bool {
        self.apps.holds_app(path_key)
    }

    /// The installed apps this layout knows.
    pub fn apps(&self) -> &InstalledApps {
        &self.apps
    }

    /// The installed apps whose folders are this folder or inside it, each
    /// with its uninstall command: what an Uninstall button would run.
    pub fn apps_in(&self, path: &Path) -> Vec<InstalledApp> {
        self.apps.apps_in(path).into_iter().cloned().collect()
    }

    /// [`Layout::apps_in`] with each app's quiet uninstall command too.
    pub fn uninstallers_in(&self, path: &Path) -> Vec<Uninstaller> {
        self.apps.uninstallers_in(path)
    }

    /// True when a finished scan of this layout is timed and kept, so the
    /// next scan of the drive can say how long is left. Only real drives are:
    /// not the demo, not the folders tests make.
    pub fn remembers_scans(&self) -> bool {
        self.remember_scans
    }

    pub fn is_root(&self, path_key: &str) -> bool {
        self.root_keys.contains(path_key)
    }

    /// True when another root lies somewhere inside this folder.
    pub fn holds_root(&self, path_key: &str) -> bool {
        self.root_keys.iter().any(|r| inside(r, path_key))
    }

    /// True for a root measured and listed as one item. See [`Root::name`].
    pub fn is_named_root(&self, path_key: &str) -> bool {
        self.named_keys.contains(path_key)
    }

    /// What the root at this path is called ("CapCut cache"), for lists.
    /// None for any other path, which goes by its own name.
    pub fn root_name(&self, path: &Path) -> Option<&str> {
        let target = key(path);
        if !self.is_named_root(&target) {
            return None;
        }
        self.roots.iter().find(|r| key(&r.path) == target).and_then(|r| r.name.as_deref())
    }

    /// The named root this path is, or lies inside: an item inside
    /// `CapCut\User Data\Cache` belongs to "CapCut cache".
    pub fn named_root(&self, path: &Path) -> Option<&Root> {
        let target = key(path);
        let at = self.named_keys.iter().find(|r| at_or_inside(&target, r))?;
        self.roots.iter().find(|r| key(&r.path) == *at)
    }

    /// True when roots lie inside this folder and every one of them is named:
    /// an app folder around its caches. The scan then lists the folder as one
    /// item without them, instead of listing what is inside it piece by piece.
    pub fn holds_only_named_roots(&self, path_key: &str) -> bool {
        let mut held = self.root_keys.iter().filter(|r| inside(r, path_key)).peekable();
        held.peek().is_some() && held.all(|r| self.named_keys.contains(r))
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
                "$recycle.bin"
                | "system volume information"
                | "recovery"
                | "$winreagent"
                | "$sysreset"
                | "config.msi"
                | "documents and settings"
                | "msocache"
                | "onedrivetemp" => return None,
                "windows" if self.drive.is_system() => return None,
                "pagefile.sys" | "hiberfil.sys" | "swapfile.sys" | "dumpstack.log" | "dumpstack.log.tmp" | "windows.old"
                | "$windows.~bt" | "$windows.~ws" | "$getcurrent" => return Some(System),
                "windowsapps" | "modifiablewindowsapps" | "wpsystem" => return Some(System),
                "program files"
                | "program files (x86)"
                | "steamlibrary"
                | "steam"
                | "games"
                | "epic games"
                | "xboxgames"
                | "gog games"
                | "riot games" => return Some(Apps),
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
        if let Some(hidden) = hidden
            && name.starts_with('.')
        {
            return Some(hidden);
        }
        Some(inherited)
    }

    /// Marks folders whose contents are off-limits too, not only the folder
    /// itself: one file in ~\.ssh is a private key, one file in a browser
    /// profile is its saved passwords. Sealed folders are also protected.
    /// Plain protection (Users, AppData) covers only the folder: leftover app
    /// folders inside AppData\Local and Roaming are what people come to clear.
    pub fn seal(mut self, folders: Vec<PathBuf>) -> Layout {
        for folder in folders {
            let folder = key(&folder);
            self.protected.insert(folder.clone());
            self.needed_keys.push(folder.clone());
            self.sealed_keys.push(folder);
        }
        self
    }

    /// True for a path strictly inside a sealed folder. A scan root that lies
    /// strictly inside that folder (a browser's Cache) keeps its contents
    /// clearable: those roots are there to be cleared.
    pub fn is_sealed_in(&self, path_key: &str) -> bool {
        self.sealed_keys.iter().any(|sealed| {
            inside(path_key, sealed) && !self.root_keys.iter().any(|root| inside(root, sealed) && at_or_inside(path_key, root))
        })
    }

    /// Folders whose removal would break Windows or this account, whatever is inside.
    pub fn is_protected(&self, path_key: &str) -> bool {
        self.protected.contains(path_key)
    }

    /// True when a protected folder, a root or a managed folder lies somewhere
    /// inside this one: removing it would take that folder too.
    pub fn holds_protected(&self, path_key: &str) -> bool {
        self.holds_root(path_key) || self.holds_needed(path_key)
    }

    /// True when a folder Windows, this account or an installer needs lies
    /// somewhere inside this one. Plain scan roots do not count.
    pub fn holds_needed(&self, path_key: &str) -> bool {
        self.needed_keys.iter().any(|p| inside(p, path_key)) || self.managed.iter().any(|(dir, _)| inside(dir, path_key))
    }

    /// True for a path inside a root that has a junction or link above it.
    pub fn through_link(&self, path_key: &str) -> bool {
        self.linked_keys.iter().any(|r| at_or_inside(path_key, r))
    }

    /// Why a folder, and everything inside it, must be left to the tool that owns it.
    pub fn managed_by(&self, path_key: &str) -> Option<&'static str> {
        self.managed.iter().find(|(dir, _)| at_or_inside(path_key, dir)).map(|(_, why)| crate::i18n::text(why))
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
    let (mut parts, sealed) = parts_for(drive, &env);
    if let Some(bin) = recycle::bin_folder(&drive.root) {
        parts.roots.push(Root::new(bin, Trash));
    }
    keep_real_roots(&mut parts.roots);
    parts.look_only = if drive.read_only {
        Some(t!("layout.read_only").to_string())
    } else if !drive.is_system() && drive.root.join("Windows\\System32").exists() {
        Some(t!("layout.other_windows").to_string())
    } else {
        None
    };
    let apps = apps::refresh();
    if drive.is_system() {
        // Caches inside app folders, found under the same rules this layout
        // will enforce: nothing sealed, managed, linked or installed is looked in.
        let known = Layout::new(parts.clone()).seal(sealed.clone()).with_apps(apps.clone());
        parts.roots.extend(appcaches::discover(&known, &appcaches::app_data(&env)));
    }
    let mut layout = Layout::new(parts).seal(sealed).with_apps(apps).with_kept(Kept::load());
    layout.remember_scans = true;
    layout
}

/// The folders to measure and guard on a drive, before checking which of
/// them exist, and the folders to seal.
pub(crate) fn parts_for(drive: &Drive, env: &Env) -> (LayoutParts, Vec<PathBuf>) {
    let home = env.home.clone();
    let mut roots = Vec::new();
    let mut skip = Vec::new();
    let mut protected = Vec::new();
    let mut sealed = Vec::new();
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
            // Pictures, Documents, Downloads, ... are added below, wherever they are.
            r(h("OneDrive"), Documents),
            r(drive.root.join("Users\\Public"), Documents),
            // The rest of the home folder: project folders count as your
            // files, dot-folders (~\.vscode-server, ~\.conda, ...) as developer tooling.
            Root { path: home.clone(), category: Documents, hidden: Some(Developer), name: None },
            // Folders at the top of the drive (C:\xampp, C:\Games, ...).
            r(drive.root.clone(), Documents),
            // Folders of loose temporary files and of many tools' caches:
            // what is inside them is listed piece by piece.
            r(l("Temp"), Caches),
            r(l("Microsoft\\Windows\\INetCache"), Caches),
            r(h(".cache"), Caches),
        ]);
        // Caches listed as one item each, under the name of what they belong to.
        let n = |path: PathBuf, name: String| Root::named(path, Caches, name);
        roots.extend([
            n(l("npm-cache"), t!("cache.of", app = "npm")),
            n(l("pip\\Cache"), t!("cache.of", app = "pip")),
            n(l("Yarn\\Cache"), t!("cache.of", app = "Yarn")),
            n(l("Yarn\\Berry\\cache"), t!("cache.of", app = "Yarn Berry")),
            // pnpm's metadata cache. Its package store (AppData\Local\pnpm\store)
            // stays in Developer: projects hard-link their packages from it, so
            // deleting it frees little while they still use it, and `pnpm
            // store prune` already removes exactly what no project uses.
            n(l("pnpm-cache"), t!("cache.of", app = "pnpm")),
            n(l("NuGet\\v3-cache"), t!("cache.nuget_http").into()),
            n(l("go-build"), t!("cache.go_build").into()),
            n(l("CrashDumps"), t!("cache.crash_dumps").into()),
            n(l("D3DSCache"), t!("cache.directx").into()),
            n(l("NVIDIA\\DXCache"), t!("cache.nvidia_directx").into()),
            n(l("NVIDIA\\GLCache"), t!("cache.nvidia_opengl").into()),
            n(l("Google\\Chrome\\User Data\\Default\\Cache"), t!("cache.of", app = "Chrome")),
            n(l("Google\\Chrome\\User Data\\Default\\Code Cache"), t!("cache.code_of", app = "Chrome")),
            n(l("Microsoft\\Edge\\User Data\\Default\\Cache"), t!("cache.of", app = "Edge")),
            n(l("Microsoft\\Edge\\User Data\\Default\\Code Cache"), t!("cache.code_of", app = "Edge")),
            n(l("BraveSoftware\\Brave-Browser\\User Data\\Default\\Cache"), t!("cache.of", app = "Brave")),
            n(a("Code\\Cache"), t!("cache.of", app = "VS Code")),
            n(a("Code\\CachedData"), t!("cache.vscode_data").into()),
            n(h(".gradle\\caches"), t!("cache.of", app = "Gradle")),
            n(h(".cargo\\registry\\cache"), t!("cache.cargo").into()),
        ]);

        skip.extend([
            // Store apps: only Windows may read it. Counts as System data.
            env.program_files.join("WindowsApps"),
            // Links to Store apps, not files.
            l("Microsoft\\WindowsApps"),
        ]);

        // Only the folder itself is guarded: what is inside Users and AppData
        // stays removable after a confirm, as leftovers of uninstalled apps in
        // AppData\Local and Roaming are worth clearing. Packages and
        // ProgramData\Microsoft are also managed, which covers their contents.
        // Local\Mozilla holds only caches Firefox rebuilds (its profile names
        // are random, so no cache root can reach them); its passwords and
        // cookies are in Roaming\Mozilla, which is sealed below.
        protected.extend([drive.root.join("Users"), h("AppData"), l("Packages"), env.program_data.join("Microsoft"), l("Mozilla")]);

        // The folder and everything inside it: keys, browser profiles (saved
        // passwords, cookies) and the settings and credentials Windows keeps
        // for this account. The cache roots above that lie inside them stay clearable.
        sealed.extend([
            l("Microsoft"),
            a("Microsoft"),
            l("Google\\Chrome\\User Data"),
            l("Google\\Chrome Beta\\User Data"),
            l("Google\\Chrome SxS\\User Data"),
            l("Microsoft\\Edge\\User Data"),
            l("BraveSoftware\\Brave-Browser\\User Data"),
            l("Chromium\\User Data"),
            l("Vivaldi\\User Data"),
            // Opera keeps its profiles (Opera Stable, Opera GX Stable) in
            // Roaming; Local\Opera Software holds only its caches.
            a("Opera Software"),
            a("Mozilla"),
            h(".ssh"),
            h(".gnupg"),
            // Native GnuPG (Gpg4win, winget GnuPG) keeps its keys here; ~\.gnupg is Git for Windows' gpg.
            a("gnupg"),
        ]);

        managed.extend([
            (drive.root.join("Windows"), WINDOWS),
            (env.program_files.clone(), PROGRAM),
            (env.program_files_x86.clone(), PROGRAM),
            (l("Programs"), PROGRAM),
            (env.program_data.join("Microsoft"), WINDOWS),
            (l("Microsoft\\WindowsApps"), WINDOWS),
            (l("Packages"), "refuse.packages"),
            (l("Docker\\wsl"), "refuse.docker"),
            (h("scoop\\apps"), "refuse.scoop"),
            (h(".rustup\\toolchains"), "refuse.rustup"),
        ]);
    } else {
        roots.push(Root::new(drive.root.clone(), Documents));
    }
    roots.extend(user_folders_on(drive, env, &roots, &managed));

    // On every drive: installed programs and Store apps belong to their installer.
    for (i, folder) in DRIVE_MANAGED.iter().enumerate() {
        managed.push((drive.root.join(folder), if i < 2 { PROGRAM } else { STORE }));
    }

    (LayoutParts { drive: drive.clone(), home, roots, look_only: None, skip, protected, managed }, sealed)
}

/// The account's own folders that are on this drive, wherever Windows keeps
/// them: `D:\Downloads` counts as Documents on D:, `~\OneDrive\Pictures` as
/// Photos on C:. One on another drive is left to that drive's layout. Never
/// the drive itself, a folder already measured, or one inside a managed folder.
fn user_folders_on(drive: &Drive, env: &Env, roots: &[Root], managed: &[(PathBuf, &'static str)]) -> Vec<Root> {
    let drive_key = key(&drive.root);
    let mut taken: HashSet<String> = roots.iter().map(|r| key(&r.path)).collect();
    env.folders
        .roots()
        .into_iter()
        .filter(|root| {
            let k = key(&root.path);
            inside(&k, &drive_key) && !managed.iter().any(|(dir, _)| at_or_inside(&k, &key(dir))) && taken.insert(k)
        })
        .collect()
}

/// Keeps roots that exist and are real folders. A root that is a junction or
/// link points somewhere else: measuring or clearing it would act on that place.
fn keep_real_roots(roots: &mut Vec<Root>) {
    roots.retain(|r| r.path.exists() && !is_link_path(&r.path));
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
                Root { path: home.clone(), category: Documents, hidden: Some(Developer), name: None },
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
        assert_eq!(l.managed_by("c:\\program files"), Some("program"));
        assert_eq!(l.managed_by("c:\\program files (x86)"), None);
        assert!(l.inside_category(Trash, Path::new("C:\\$Recycle.Bin\\S-1-5-21-1\\$RABC")));
    }

    #[test]
    fn guards_folders_that_hold_protected_ones() {
        let drive = Drive::new('C', "Windows", "NTFS", DriveKind::System);
        let home = PathBuf::from("C:\\Users\\mo");
        let local = home.join("AppData\\Local");
        let l = Layout::new(LayoutParts {
            roots: vec![Root::new(local.clone(), Apps), Root::new(local.join("Google\\Chrome\\User Data\\Default\\Cache"), Caches)],
            drive,
            home,
            look_only: None,
            skip: vec![],
            protected: vec![local.join("Google\\Chrome\\User Data")],
            managed: vec![(PathBuf::from("C:\\Users\\mo\\scoop\\apps"), "scoop")],
        });
        assert!(l.holds_protected("c:\\users\\mo\\appdata\\local\\google"));
        assert!(l.holds_protected("c:\\users\\mo\\appdata\\local\\google\\chrome"));
        assert!(l.holds_protected("c:\\users\\mo\\appdata\\local\\google\\chrome\\user data\\default"));
        assert!(l.holds_protected("c:\\users\\mo\\scoop"));
        assert!(!l.holds_protected("c:\\users\\mo\\appdata\\local\\slack"));
        assert!(!l.holds_protected("c:\\users\\mo\\appdata\\local\\google\\chrome\\user data\\default\\cache\\x"));
        // Holding only a cache root is not holding something Windows needs.
        assert!(l.holds_needed("c:\\users\\mo\\appdata\\local\\google"));
        assert!(!l.holds_needed("c:\\users\\mo\\appdata\\local\\google\\chrome\\user data\\default"));
        assert!(l.holds_needed("c:\\users"), "home counts although it is a root");
    }

    #[test]
    fn sealed_folders_keep_their_contents_but_not_their_cache_roots() {
        let l = layout().seal(vec![PathBuf::from("C:\\Users\\mo\\.ssh"), PathBuf::from("C:\\Users\\mo\\profile")]);
        assert!(l.is_sealed_in("c:\\users\\mo\\.ssh\\id_ed25519"));
        assert!(l.is_sealed_in("c:\\users\\mo\\.ssh\\old\\id_rsa"));
        assert!(!l.is_sealed_in("c:\\users\\mo\\.ssh"), "the folder itself is protected, not sealed in");
        assert!(l.is_protected("c:\\users\\mo\\.ssh"));
        assert!(l.holds_needed("c:\\users\\mo"));
        assert!(!l.is_sealed_in("c:\\users\\mo\\.ssh-backup\\id_rsa"));
        assert!(!l.is_sealed_in("c:\\users\\mo\\.sshx"));
        assert!(!l.is_sealed_in("c:\\users\\mo\\downloads\\id_rsa"));

        // A root strictly inside a sealed folder opens it up, but only below that root.
        let l = Layout::new(LayoutParts {
            roots: vec![Root::new(PathBuf::from("C:\\Users\\mo\\profile\\Cache"), Caches)],
            drive: Drive::new('C', "Windows", "NTFS", DriveKind::System),
            home: PathBuf::from("C:\\Users\\mo"),
            look_only: None,
            skip: vec![],
            protected: vec![],
            managed: vec![],
        })
        .seal(vec![PathBuf::from("C:\\Users\\mo\\profile")]);
        assert!(!l.is_sealed_in("c:\\users\\mo\\profile\\cache\\f_0001"));
        assert!(!l.is_sealed_in("c:\\users\\mo\\profile\\cache"));
        assert!(l.is_sealed_in("c:\\users\\mo\\profile\\cookies"));
        assert!(l.is_sealed_in("c:\\users\\mo\\profile\\cache2\\x"), "a look-alike of the root stays sealed");
    }

    #[test]
    fn only_real_drives_remember_scan_times_and_know_installed_apps() {
        assert!(!crate::test_util::system_layout().remembers_scans());
        let drive = Drive::new(crate::drives::system_letter(), "Windows", "NTFS", DriveKind::System);
        let real = layout_for(&drive);
        assert!(real.remembers_scans());
        // Installed apps are refused whole; nothing is found inside a made-up folder.
        assert!(!real.holds_app("c:\\sh-test\\nothing here"));
        for app in crate::apps::installed().all() {
            assert!(real.holds_app(&key(&app.folder)), "{}", app.folder.display());
        }
    }

    #[test]
    fn no_root_on_the_system_drive_is_sealed_inside() {
        let l = crate::test_util::system_layout();
        for root in &l.roots {
            let inside_root = key(&root.path.join("f_0001"));
            assert!(!l.is_sealed_in(&inside_root), "{} would be unclearable", root.path.display());
        }
        // What the sealed folders keep outside those roots stays sealed.
        for path in [
            "c:\\users\\mo\\.ssh\\id_ed25519",
            "c:\\users\\mo\\.gnupg\\private-keys-v1.d\\a.key",
            "c:\\users\\mo\\appdata\\roaming\\gnupg\\private-keys-v1.d\\a.key",
            "c:\\users\\mo\\appdata\\local\\google\\chrome\\user data\\default\\login data",
            "c:\\users\\mo\\appdata\\local\\google\\chrome beta\\user data\\default\\login data",
            "c:\\users\\mo\\appdata\\local\\microsoft\\edge\\user data\\local state",
            "c:\\users\\mo\\appdata\\local\\bravesoftware\\brave-browser\\user data\\default\\cookies",
            "c:\\users\\mo\\appdata\\local\\chromium\\user data\\default\\cookies",
            "c:\\users\\mo\\appdata\\local\\vivaldi\\user data\\default\\login data",
            "c:\\users\\mo\\appdata\\roaming\\opera software\\opera stable\\login data",
            "c:\\users\\mo\\appdata\\roaming\\mozilla\\firefox\\profiles\\x.default\\logins.json",
            "c:\\users\\mo\\appdata\\local\\microsoft\\credentials\\abc",
            "c:\\users\\mo\\appdata\\roaming\\microsoft\\protect\\s-1-5-21\\key",
        ] {
            assert!(l.is_sealed_in(path), "{path}");
        }
        // The sealed folders themselves cannot be removed either.
        assert!(l.is_protected("c:\\users\\mo\\appdata\\roaming\\gnupg"));
        assert!(l.is_protected("c:\\users\\mo\\appdata\\local\\vivaldi\\user data"));
        assert!(l.is_protected("c:\\users\\mo\\appdata\\roaming\\opera software"));
        // Leftovers of uninstalled apps are not.
        assert!(!l.is_sealed_in("c:\\users\\mo\\appdata\\local\\oldapp"));
        assert!(!l.is_sealed_in("c:\\users\\mo\\appdata\\roaming\\oldapp\\settings.json"));
        assert!(!l.is_sealed_in("c:\\users\\mo\\appdata\\local\\google\\chrome\\application"));
        // Local\Mozilla holds only caches Firefox rebuilds: the folder is
        // guarded, but what is inside it can be cleared.
        assert!(!l.is_sealed_in("c:\\users\\mo\\appdata\\local\\mozilla\\firefox\\profiles\\x.default\\cache2"));
        assert!(l.is_protected("c:\\users\\mo\\appdata\\local\\mozilla"));
        assert!(!l.is_protected("c:\\users\\mo\\appdata\\local\\mozilla\\firefox\\profiles\\x.default\\cache2"));
        assert!(!l.is_sealed_in("c:\\users\\mo\\appdata\\local\\opera software\\opera stable\\cache"));
    }

    #[test]
    fn knows_roots_below_a_link() {
        let base = crate::test_util::temp_folder("linked-above");
        let real = base.join("real");
        std::fs::create_dir_all(real.join("cache")).unwrap();
        let link = base.join("link");
        if !crate::test_util::junction(&link, &real) {
            eprintln!("skipped: could not make a junction");
            std::fs::remove_dir_all(&base).unwrap();
            return;
        }
        let roots = vec![Root::new(link.join("cache"), Caches), Root::new(real.join("cache"), Caches)];
        let l = crate::test_util::layout(&base, roots, vec![]);
        assert!(l.through_link(&key(&link.join("cache"))));
        assert!(l.through_link(&key(&link.join("cache\\old.tmp"))));
        assert!(!l.through_link(&key(&real.join("cache\\old.tmp"))));
        std::fs::remove_dir(&link).unwrap();
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn program_and_store_folders_are_managed_on_every_drive() {
        // Only reads: a drive letter that is almost never in use.
        let l = layout_for(&Drive::new('Q', "Data", "NTFS", DriveKind::Data));
        let (program, store) = (crate::i18n::text(PROGRAM), crate::i18n::text(STORE));
        assert_eq!(l.managed_by("q:\\program files"), Some(program));
        assert_eq!(l.managed_by("q:\\program files (x86)\\game"), Some(program));
        assert_eq!(l.managed_by("q:\\windowsapps"), Some(store));
        assert_eq!(l.managed_by("q:\\modifiablewindowsapps\\app"), Some(store));
        assert_eq!(l.managed_by("q:\\wpsystem\\s-1-5-21"), Some(store));
        assert_eq!(program, "Installed program · uninstall it in Settings › Apps.");
        let french = crate::i18n::scoped(crate::i18n::Lang::Fr, || l.managed_by("q:\\windowsapps"));
        assert_eq!(
            french,
            Some("Applis du Store · Windows s'en occupe ; déplacez-les ou désinstallez-les dans Paramètres › Applications.")
        );
        assert_eq!(l.managed_by("q:\\games"), None);
        assert!(l.holds_protected("q:\\"));
    }

    #[test]
    fn places_store_folders_in_system() {
        let l = layout();
        assert_eq!(l.place("c:\\", "WindowsApps", Documents, None), Some(System));
        assert_eq!(l.place("c:\\", "WpSystem", Documents, None), Some(System));
    }

    #[test]
    fn user_folders_count_where_windows_keeps_them() {
        let home = PathBuf::from("C:\\Users\\mo");
        let mut folders = UserFolders::under(&home);
        folders.documents = home.join("OneDrive\\Documents");
        folders.pictures = home.join("OneDrive\\Pictures");
        folders.downloads = PathBuf::from("D:\\Downloads");
        folders.videos = PathBuf::from("D:\\");
        folders.music = PathBuf::from("C:\\Program Files\\Music");
        let env = Env {
            folders,
            local: home.join("AppData\\Local"),
            roaming: home.join("AppData\\Roaming"),
            home: home.clone(),
            program_files: PathBuf::from("C:\\Program Files"),
            program_files_x86: PathBuf::from("C:\\Program Files (x86)"),
            program_data: PathBuf::from("C:\\ProgramData"),
        };
        let category_of = |roots: &[Root], path: &str| {
            let k = key(Path::new(path));
            let found: Vec<CategoryId> = roots.iter().filter(|r| key(&r.path) == k).map(|r| r.category).collect();
            assert!(found.len() <= 1, "{path} is a root twice: {found:?}");
            found.first().copied()
        };
        let c = parts_for(&Drive::new('C', "Windows", "NTFS", DriveKind::System), &env).0.roots;
        assert_eq!(category_of(&c, "C:\\Users\\mo\\OneDrive\\Documents"), Some(Documents));
        assert_eq!(category_of(&c, "C:\\Users\\mo\\OneDrive\\Pictures"), Some(Photos));
        assert_eq!(category_of(&c, "C:\\Users\\mo\\Desktop"), Some(Documents), "not moved: in the home folder");
        assert_eq!(category_of(&c, "C:\\Users\\mo\\Documents"), None, "the old place is just a folder in home now");
        assert_eq!(category_of(&c, "D:\\Downloads"), None, "another drive's folder is left to that drive");
        assert_eq!(category_of(&c, "C:\\Program Files\\Music"), None, "never inside a managed folder");
        let d = parts_for(&Drive::new('D', "Data", "NTFS", DriveKind::Data), &env).0.roots;
        assert_eq!(category_of(&d, "D:\\Downloads"), Some(Documents));
        assert_eq!(category_of(&d, "D:\\"), Some(Documents), "the drive itself stays one root, not Videos");
        assert_eq!(d.len(), 2, "{d:?}");
        // On D:, the moved Downloads folder is guarded like the one in home.
        let l = Layout::new(parts_for(&Drive::new('D', "Data", "NTFS", DriveKind::Data), &env).0);
        assert!(l.is_protected("d:\\downloads"));
        assert!(!l.is_protected("d:\\downloads\\setup.exe"));
    }

    #[cfg(windows)]
    #[test]
    fn reads_this_accounts_folders_from_windows() {
        let home = Env::current().home;
        let folders = UserFolders::current(&home);
        for path in [&folders.pictures, &folders.documents, &folders.downloads, &folders.desktop] {
            assert!(path.is_absolute(), "{}", path.display());
        }
    }

    #[test]
    fn drops_roots_that_are_links() {
        let base = std::env::temp_dir().join(format!("spacehound-linkroot-{}", std::process::id()));
        let real = base.join("real");
        let link = base.join("link");
        std::fs::create_dir_all(&real).unwrap();
        if !crate::test_util::junction(&link, &real) {
            eprintln!("skipped: could not make a junction");
            std::fs::remove_dir_all(&base).unwrap();
            return;
        }
        let mut roots = vec![Root::new(real.clone(), Caches), Root::new(link.clone(), Caches), Root::new(base.join("missing"), Caches)];
        keep_real_roots(&mut roots);
        let kept: Vec<PathBuf> = roots.into_iter().map(|r| r.path).collect();
        assert_eq!(kept, vec![real]);
        std::fs::remove_dir(&link).unwrap();
        std::fs::remove_dir_all(&base).unwrap();
    }
}
