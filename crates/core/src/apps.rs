//! Programs installed on this PC and the folders they live in. Many apps
//! (CapCut, Discord, Teams, Slack) install into AppData, where spacehound
//! would otherwise offer the whole app for the Recycle Bin: removing it that
//! way breaks the app and leaves it listed in Settings › Apps. Their folders
//! are refused as a whole; the caches inside them stay removable.

use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

use serde::Serialize;

use crate::paths::{at_or_inside, inside, key};
use crate::sys::{Hive, RegKey, is_link};

/// Why an installed app's folder is left alone, for the "Can't remove" line.
pub const INSTALLED_REFUSAL: &str = "Installed app · uninstall it in Settings › Apps or with its own uninstaller.";
/// The label's reason for an installed app's folder.
pub const INSTALLED_REASON: &str = "installed app · uninstall it in settings › apps or with its own uninstaller";
/// What the tag beside an installed app's folder says, in both apps.
pub const INSTALLED_TAG: &str = "installed app";
/// Why a folder holding one installed app, but not the app's own, is left alone.
pub const HOLDS_APP_REFUSAL: &str = "It holds an installed app · uninstall it in Settings › Apps first.";
/// Why a folder holding several installed apps is left alone: there is no
/// one app to uninstall (AppData\Local\Programs, D:\Tools).
pub const HOLDS_APPS_REFUSAL: &str = "It holds installed apps · uninstall them in Settings › Apps first.";
/// Why a Package Cache folder, and what is inside it, is left alone.
pub const INSTALLER_CACHE_REFUSAL: &str = "Installer cache · programs need it to repair or uninstall themselves.";
/// The label's reason for a Package Cache folder and what is inside it.
pub const INSTALLER_CACHE_REASON: &str = "installer cache · programs need it to repair or uninstall themselves";

/// True for a Package Cache folder (ProgramData\Package Cache, AppData\Local\
/// Package Cache) and anything inside it. Visual C++, .NET and Python
/// installers keep a copy of themselves there, one folder per product, and
/// run it again to repair or uninstall that product: it is listed as each
/// product's uninstaller, so the folder above holds many apps, not one.
pub fn is_installer_cache(path_key: &str) -> bool {
    path_key.split('\\').any(|part| part == "package cache")
}

const UNINSTALL_KEYS: [&str; 2] =
    [r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall", r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall"];

/// One program, and one folder it lives in.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct InstalledApp {
    /// "CapCut", as Settings › Apps shows it.
    pub name: String,
    pub folder: PathBuf,
    /// The command its uninstaller runs, as Windows lists it. None when
    /// Windows lists none.
    pub uninstall: Option<String>,
}

/// What an entry under the registry's Uninstall keys says about one program.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UninstallEntry {
    /// The entry's key name, used when it has no display name.
    pub id: String,
    pub display_name: Option<String>,
    pub install_location: Option<String>,
    pub display_icon: Option<String>,
    pub uninstall_string: Option<String>,
    /// QuietUninstallString: the same uninstaller, run without its window.
    pub quiet_uninstall_string: Option<String>,
}

/// What an Uninstall button needs for one installed app. Nothing here is
/// ever run by spacehound itself.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Uninstaller {
    /// "CapCut", as Settings › Apps shows it.
    pub name: String,
    pub folder: PathBuf,
    /// UninstallString: runs the app's own uninstaller. Most ask first;
    /// some remove the app at once (see [`removes_at_once`]).
    pub command: Option<String>,
    /// QuietUninstallString, when the app lists one: removes it without asking.
    pub quiet: Option<String>,
}

/// Installed apps by folder.
#[derive(Clone, Debug, Default)]
pub struct InstalledApps {
    apps: Vec<(String, InstalledApp)>,
    /// QuietUninstallString by folder key, for the apps that list one.
    quiet: Vec<(String, String)>,
}

impl InstalledApps {
    /// One entry per folder; the first app named for a folder keeps it.
    pub fn new(apps: Vec<InstalledApp>) -> InstalledApps {
        InstalledApps::with_quiet(apps.into_iter().map(|app| (app, None)).collect())
    }

    /// [`InstalledApps::new`], with each app's quiet uninstall command.
    pub fn with_quiet(apps: Vec<(InstalledApp, Option<String>)>) -> InstalledApps {
        let mut out: Vec<(String, InstalledApp)> = Vec::new();
        let mut quiet = Vec::new();
        for (app, silent) in apps {
            let folder = key(&app.folder);
            if !out.iter().any(|(k, _)| *k == folder) {
                if let Some(silent) = silent {
                    quiet.push((folder.clone(), silent));
                }
                out.push((folder, app));
            }
        }
        InstalledApps { apps: out, quiet }
    }

    /// What this PC has installed: the Uninstall keys of this account and of
    /// the machine (both views), and Squirrel apps in `local` (AppData\Local).
    pub fn read(local: &Path) -> InstalledApps {
        let entries = read_uninstall_entries();
        let mut apps: Vec<(InstalledApp, Option<String>)> = on_disk(from_entries(&entries))
            .into_iter()
            .map(|app| {
                let quiet = quiet_for(&app, &entries);
                (app, quiet)
            })
            .collect();
        apps.extend(squirrel_apps(local).into_iter().map(|app| {
            let quiet = app.uninstall.as_ref().map(|command| format!("{command} -s"));
            (app, quiet)
        }));
        InstalledApps::with_quiet(apps)
    }

    /// The uninstallers of the apps whose folders are this folder or inside
    /// it: name, folder, and both commands. Empty when removing the folder
    /// would take no app.
    pub fn uninstallers_in(&self, path: &Path) -> Vec<Uninstaller> {
        self.apps_in(path)
            .into_iter()
            .map(|app| {
                let folder = key(&app.folder);
                let quiet = self.quiet.iter().find(|(k, _)| *k == folder).map(|(_, q)| q.clone());
                Uninstaller { name: app.name.clone(), folder: app.folder.clone(), command: app.uninstall.clone(), quiet }
            })
            .collect()
    }

    pub fn all(&self) -> impl Iterator<Item = &InstalledApp> {
        self.apps.iter().map(|(_, app)| app)
    }

    pub fn is_empty(&self) -> bool {
        self.apps.is_empty()
    }

    /// True when the folder is an installed app's folder or holds one:
    /// removing it would take the app with it. Things inside an app's
    /// folder (its caches, logs) are not covered.
    pub fn holds_app(&self, path_key: &str) -> bool {
        self.apps.iter().any(|(folder, _)| at_or_inside(folder, path_key))
    }

    /// The app this folder is, so it can be labelled and refused as that app:
    /// the app's own folder, or the folder right above it when that is named
    /// after the app and holds no other (CapCut for CapCut\Apps). A folder that
    /// merely holds apps (AppData\Local\Programs, a Package Cache, D:\Tools)
    /// is none: there is no one app to uninstall.
    pub fn app_at(&self, path_key: &str) -> Option<&InstalledApp> {
        if let Some((_, app)) = self.apps.iter().find(|(folder, _)| folder == path_key) {
            return Some(app);
        }
        let folder_name = path_key.rsplit('\\').next().filter(|n| !n.is_empty())?;
        let held: Vec<&(String, InstalledApp)> = self.apps.iter().filter(|(folder, _)| inside(folder, path_key)).collect();
        let (_, first) = held.first()?;
        let right_above = held.iter().any(|(folder, _)| folder.rsplit_once('\\').is_some_and(|(parent, _)| parent == path_key));
        let one_app = held.iter().all(|(_, app)| app.name == first.name);
        (right_above && one_app && first.name.to_lowercase().contains(folder_name)).then_some(first)
    }

    /// The apps whose folders are this folder or inside it, for an Uninstall
    /// button. Empty when removing the folder would take no app.
    pub fn apps_in(&self, path: &Path) -> Vec<&InstalledApp> {
        let target = key(path);
        self.apps.iter().filter(|(folder, _)| at_or_inside(folder, &target)).map(|(_, app)| app).collect()
    }
}

/// None until first read.
static INSTALLED: RwLock<Option<Arc<InstalledApps>>> = RwLock::new(None);

/// The installed apps labels go by: read from this PC the first time, again
/// on [`refresh`], or the made-up ones of the demo.
pub fn installed() -> Arc<InstalledApps> {
    let known = match INSTALLED.read() {
        Ok(apps) => apps.clone(),
        Err(poisoned) => poisoned.into_inner().clone(),
    };
    known.unwrap_or_else(refresh)
}

/// Reads this PC's installed apps again, so an app installed or uninstalled
/// since the last scan is seen.
pub fn refresh() -> Arc<InstalledApps> {
    let apps = Arc::new(InstalledApps::read(&crate::layout::Env::current().local));
    set_installed(apps.clone());
    apps
}

/// Replaces the installed apps labels go by (the demo has its own).
pub fn set_installed(apps: Arc<InstalledApps>) {
    match INSTALLED.write() {
        Ok(mut current) => *current = Some(apps),
        Err(poisoned) => *poisoned.into_inner() = Some(apps),
    }
}

/// Every entry under the Uninstall keys this account can read.
pub fn read_uninstall_entries() -> Vec<UninstallEntry> {
    let mut entries = Vec::new();
    for hive in [Hive::CurrentUser, Hive::LocalMachine] {
        for path in UNINSTALL_KEYS {
            let Some(uninstall) = RegKey::open(hive, path) else { continue };
            for id in uninstall.subkeys() {
                let Some(app) = uninstall.open_in(&id) else { continue };
                entries.push(UninstallEntry {
                    display_name: app.string("DisplayName"),
                    install_location: app.string("InstallLocation"),
                    display_icon: app.string("DisplayIcon"),
                    uninstall_string: app.string("UninstallString"),
                    quiet_uninstall_string: app.string("QuietUninstallString"),
                    id,
                });
            }
        }
    }
    entries
}

/// The folders each entry points at: where it was installed, and the folders
/// of its icon and its uninstaller. Folders that are not an app's own (the
/// top of a drive, Windows, a Temp folder) are left out.
pub fn from_entries(entries: &[UninstallEntry]) -> Vec<InstalledApp> {
    let mut apps = Vec::new();
    for entry in entries {
        let name = entry_name(entry);
        let folders = [
            entry.install_location.as_deref().and_then(location_folder),
            entry.display_icon.as_deref().and_then(|icon| program_path(icon).and_then(|p| p.parent().map(Path::to_path_buf))),
            entry.uninstall_string.as_deref().and_then(|cmd| program_path(cmd).and_then(|p| p.parent().map(Path::to_path_buf))),
        ];
        for folder in folders.into_iter().flatten().filter(|f| is_app_folder(f)) {
            apps.push(InstalledApp { name: name.clone(), folder, uninstall: entry.uninstall_string.clone() });
        }
    }
    apps
}

/// The quiet uninstall command of the entry an app was read from.
fn quiet_for(app: &InstalledApp, entries: &[UninstallEntry]) -> Option<String> {
    entries
        .iter()
        .find(|e| e.uninstall_string == app.uninstall && entry_name(e) == app.name)
        .and_then(|e| e.quiet_uninstall_string.clone())
        .filter(|q| !q.trim().is_empty())
}

fn entry_name(entry: &UninstallEntry) -> String {
    entry.display_name.clone().filter(|n| !n.trim().is_empty()).unwrap_or_else(|| entry.id.clone())
}

/// InstallLocation as a folder: quotes and trailing slashes dropped, and the
/// folder of a program when an installer wrote the program's path instead.
fn location_folder(text: &str) -> Option<PathBuf> {
    let text = text.trim().trim_matches('"').trim();
    if text.is_empty() {
        return None;
    }
    let path = PathBuf::from(text);
    if text.to_lowercase().ends_with(".exe") { path.parent().map(Path::to_path_buf) } else { Some(path) }
}

/// The program at the start of a command line or icon reference:
/// `"C:\App\Update.exe" --uninstall`, `C:\App\app.exe,0`,
/// `C:\Program Files\App\unins000.exe /SILENT`. None when it names no
/// program by its full path (`MsiExec.exe /X{...}`).
pub fn program_path(command: &str) -> Option<PathBuf> {
    let command = command.trim();
    let path = if let Some(rest) = command.strip_prefix('"') {
        rest.split('"').next()?.to_string()
    } else {
        let lower = command.to_lowercase();
        match lower.find(".exe") {
            Some(end) => command.get(..end + 4)?.to_string(),
            // An icon: `C:\App\app.ico,0`.
            None => command
                .rsplit_once(',')
                .map_or(command, |(path, index)| if index.trim().parse::<i32>().is_ok() { path } else { command })
                .to_string(),
        }
    };
    let path = path.trim();
    let bytes = path.as_bytes();
    let absolute = bytes.len() > 3 && bytes[0].is_ascii_alphabetic() && &bytes[1..3] == b":\\";
    absolute.then(|| PathBuf::from(path))
}

/// The apps whose folder is still there. Uninstall entries often outlive
/// their folder (an app deleted by hand, a failed uninstall): such an entry
/// would refuse the folders above where it was, and offer an uninstaller for
/// an app that is gone.
pub fn on_disk(apps: Vec<InstalledApp>) -> Vec<InstalledApp> {
    apps.into_iter().filter(|app| app.folder.is_dir()).collect()
}

/// False for folders that hold more than one app's files: the top of a
/// drive, Windows, Temp, and the folders every app installs into (Users, a
/// home, AppData, ProgramData, Program Files, AppData\Local\Programs), which
/// some installers name as their install location.
fn is_app_folder(folder: &Path) -> bool {
    let k = key(folder);
    let Some(rest) = k.get(3..).filter(|_| k.as_bytes().get(1..3) == Some(b":\\".as_slice())) else { return false };
    let parts: Vec<&str> = rest.split('\\').filter(|p| !p.is_empty()).collect();
    let shared = matches!(
        parts.as_slice(),
        ["users" | "programdata" | "program files" | "program files (x86)"]
            | ["users", _]
            | ["users", _, "appdata"]
            | ["users", _, "appdata", "local" | "roaming" | "locallow"]
            | ["users", _, "appdata", "local", "programs"]
    );
    !parts.is_empty() && !shared && parts[0] != "windows" && !parts.contains(&"temp")
}

/// True when an uninstall command removes the app at once, with no window
/// and no question of its own: Squirrel's `Update.exe --uninstall`. What
/// spacehound asks first is then the only question there is.
pub fn removes_at_once(command: &str) -> bool {
    let program = program_path(command).map(|p| crate::paths::name(&p).to_lowercase());
    program.as_deref() == Some("update.exe") && command.to_lowercase().contains("--uninstall")
}

/// Squirrel apps (Discord, Slack, GitHub Desktop): a folder in AppData\Local
/// holding Update.exe beside `app-1.2.3` folders. Their uninstaller is
/// `Update.exe --uninstall`.
pub fn squirrel_apps(local: &Path) -> Vec<InstalledApp> {
    let Ok(entries) = std::fs::read_dir(local) else { return Vec::new() };
    let mut apps = Vec::new();
    for entry in entries.flatten() {
        let Ok(md) = entry.metadata() else { continue };
        if !md.is_dir() || is_link(&md) {
            continue;
        }
        let folder = entry.path();
        let update = folder.join("Update.exe");
        if !update.is_file() {
            continue;
        }
        let Ok(inside) = std::fs::read_dir(&folder) else { continue };
        let has_app = inside.flatten().any(|e| e.file_name().to_string_lossy().to_lowercase().starts_with("app-") && e.path().is_dir());
        if has_app {
            apps.push(InstalledApp {
                name: crate::paths::name(&folder),
                uninstall: Some(format!("\"{}\" --uninstall", update.display())),
                folder,
            });
        }
    }
    apps
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::temp_folder;

    fn entry(name: &str, location: Option<&str>, icon: Option<&str>, uninstall: Option<&str>) -> UninstallEntry {
        UninstallEntry {
            id: format!("{name}-id"),
            display_name: Some(name.into()),
            install_location: location.map(Into::into),
            display_icon: icon.map(Into::into),
            uninstall_string: uninstall.map(Into::into),
            quiet_uninstall_string: None,
        }
    }

    #[test]
    fn finds_the_program_in_a_command() {
        let p = |c: &str| program_path(c).map(|p| p.to_string_lossy().into_owned());
        assert_eq!(
            p("\"C:\\Users\\mo\\AppData\\Local\\Discord\\Update.exe\" --uninstall").as_deref(),
            Some("C:\\Users\\mo\\AppData\\Local\\Discord\\Update.exe")
        );
        assert_eq!(p("C:\\Program Files\\App\\unins000.exe /SILENT").as_deref(), Some("C:\\Program Files\\App\\unins000.exe"));
        assert_eq!(p("C:\\Apps\\Tool\\tool.EXE,0").as_deref(), Some("C:\\Apps\\Tool\\tool.EXE"));
        assert_eq!(p("C:\\Apps\\Tool\\tool.ico,-101").as_deref(), Some("C:\\Apps\\Tool\\tool.ico"));
        assert_eq!(p("MsiExec.exe /X{1234}"), None);
        assert_eq!(p(""), None);
        assert_eq!(p("\""), None);
        assert_eq!(p("é"), None);
    }

    #[test]
    fn reads_folders_from_uninstall_entries() {
        let local = "C:\\Users\\mo\\AppData\\Local";
        let entries = vec![
            entry("CapCut", Some(&format!("{local}\\CapCut\\Apps")), None, Some(&format!("\"{local}\\CapCut\\Apps\\uninst.exe\""))),
            entry("Tool", Some("\"C:\\Tools\\Tool\\\""), Some("C:\\Tools\\Tool\\bin\\tool.exe,0"), Some("MsiExec.exe /X{1234}")),
            entry("Broken", Some("C:\\"), Some("C:\\Windows\\Installer\\{1}\\icon.ico"), Some(&format!("{local}\\Temp\\setup.exe"))),
            entry("Exe as location", Some("D:\\Games\\Game\\game.exe"), None, None),
            // Installers that name a folder every app shares.
            entry("Shared", Some(&format!("{local}\\Programs")), Some(&format!("{local}\\shared.exe,0")), None),
            entry("Shared too", Some("C:\\ProgramData"), Some("C:\\Users\\mo\\app.ico"), Some("C:\\Program Files\\uninst.exe")),
        ];
        let folders: Vec<String> = from_entries(&entries).iter().map(|a| key(&a.folder)).collect();
        assert_eq!(
            folders,
            vec![
                "c:\\users\\mo\\appdata\\local\\capcut\\apps",
                "c:\\users\\mo\\appdata\\local\\capcut\\apps",
                "c:\\tools\\tool",
                "c:\\tools\\tool\\bin",
                "d:\\games\\game",
            ]
        );
        let apps = InstalledApps::new(from_entries(&entries));
        assert_eq!(apps.all().count(), 4);
        assert_eq!(
            apps.apps_in(Path::new("C:\\Users\\mo\\AppData\\Local\\CapCut"))[0].uninstall.as_deref(),
            Some(&*format!("\"{local}\\CapCut\\Apps\\uninst.exe\""))
        );
    }

    #[test]
    fn covers_the_app_folder_and_folders_above_it_but_not_inside() {
        let apps = InstalledApps::new(vec![InstalledApp {
            name: "CapCut".into(),
            folder: PathBuf::from("C:\\Users\\mo\\AppData\\Local\\CapCut\\Apps"),
            uninstall: None,
        }]);
        assert!(apps.holds_app("c:\\users\\mo\\appdata\\local\\capcut\\apps"));
        assert!(apps.holds_app("c:\\users\\mo\\appdata\\local\\capcut"));
        assert!(!apps.holds_app("c:\\users\\mo\\appdata\\local\\capcut\\user data"));
        assert!(!apps.holds_app("c:\\users\\mo\\appdata\\local\\capcut\\apps\\cache"));
        assert!(!apps.holds_app("c:\\users\\mo\\appdata\\local\\capcutter"));
        assert!(apps.apps_in(Path::new("C:\\Users\\mo\\AppData\\Local\\CapCut\\User Data")).is_empty());
    }

    fn app(name: &str, folder: &str) -> InstalledApp {
        InstalledApp { name: name.into(), folder: PathBuf::from(folder), uninstall: None }
    }

    #[test]
    fn tells_an_app_from_a_folder_that_holds_apps() {
        let apps = InstalledApps::new(vec![
            app("CapCut", "C:\\Users\\mo\\AppData\\Local\\CapCut\\Apps"),
            app("CapCut", "C:\\Users\\mo\\AppData\\Local\\CapCut\\Apps\\7.1"),
            app("Discord", "C:\\Users\\mo\\AppData\\Local\\Discord"),
            app("Microsoft OneDrive", "C:\\Users\\mo\\AppData\\Local\\Microsoft\\OneDrive\\26.1"),
            app("age", "C:\\Users\\mo\\AppData\\Local\\Microsoft\\WinGet\\Packages\\age"),
            app("Python 3.12", "C:\\Users\\mo\\AppData\\Local\\Programs\\Python\\Python312"),
            app("Microsoft Visual C++ 2022 X64", "C:\\ProgramData\\Package Cache\\{1}"),
            app("Microsoft Visual C++ 2022 X86", "C:\\ProgramData\\Package Cache\\{2}"),
            app("Editor", "D:\\Tools\\Editor"),
            app("Viewer", "D:\\Tools\\Viewer"),
            app("Only", "D:\\Single\\Only"),
        ]);
        let at = |path: &str| apps.app_at(path).map(|a| a.name.as_str());
        // The app's own folder, and the folder right above it named after it.
        assert_eq!(at("c:\\users\\mo\\appdata\\local\\capcut"), Some("CapCut"));
        assert_eq!(at("c:\\users\\mo\\appdata\\local\\capcut\\apps"), Some("CapCut"));
        assert_eq!(at("c:\\users\\mo\\appdata\\local\\discord"), Some("Discord"));
        assert_eq!(at("c:\\users\\mo\\appdata\\local\\microsoft\\onedrive"), Some("Microsoft OneDrive"));
        assert_eq!(at("c:\\users\\mo\\appdata\\local\\programs\\python"), Some("Python 3.12"));
        // Folders that only hold apps are no app, even when they hold one.
        for holder in [
            "c:\\users\\mo\\appdata\\local\\microsoft",
            "c:\\users\\mo\\appdata\\local",
            "c:\\users\\mo",
            "c:\\users\\mo\\appdata\\local\\programs",
            "c:\\programdata\\package cache",
            "c:\\programdata",
            "d:\\tools",
            "d:\\single",
            "d:\\",
            "c:\\users\\mo\\appdata\\local\\capcut\\user data",
        ] {
            assert_eq!(at(holder), None, "{holder}");
        }
        assert!(apps.holds_app("d:\\tools") && apps.holds_app("d:\\single") && apps.holds_app("c:\\programdata\\package cache"));
        assert_eq!(apps.apps_in(Path::new("D:\\Tools")).len(), 2);
    }

    #[test]
    fn knows_installer_caches() {
        assert!(is_installer_cache("c:\\programdata\\package cache"));
        assert!(is_installer_cache("c:\\programdata\\package cache\\{1}\\vc_redist.x64.exe"));
        assert!(is_installer_cache("c:\\users\\mo\\appdata\\local\\package cache"));
        assert!(!is_installer_cache("c:\\programdata\\package cache old"));
        assert!(!is_installer_cache("c:\\users\\mo\\documents\\package"));
    }

    #[test]
    fn gives_each_app_folder_its_uninstallers() {
        let local = "C:\\Users\\mo\\AppData\\Local";
        let mut capcut =
            entry("CapCut", Some(&format!("{local}\\CapCut\\Apps")), None, Some(&format!("\"{local}\\CapCut\\Apps\\uninst.exe\"")));
        capcut.quiet_uninstall_string = Some(format!("\"{local}\\CapCut\\Apps\\uninst.exe\" /S"));
        let entries = vec![capcut, entry("Tool", Some("C:\\Tools\\Tool"), None, Some("MsiExec.exe /X{1234}"))];
        let found = from_entries(&entries)
            .into_iter()
            .map(|app| {
                let quiet = quiet_for(&app, &entries);
                (app, quiet)
            })
            .collect();
        let apps = InstalledApps::with_quiet(found);
        let capcut = apps.uninstallers_in(Path::new("C:\\Users\\mo\\AppData\\Local\\CapCut"));
        assert_eq!(
            capcut,
            vec![Uninstaller {
                name: "CapCut".into(),
                folder: PathBuf::from(format!("{local}\\CapCut\\Apps")),
                command: Some(format!("\"{local}\\CapCut\\Apps\\uninst.exe\"")),
                quiet: Some(format!("\"{local}\\CapCut\\Apps\\uninst.exe\" /S")),
            }]
        );
        let tool = apps.uninstallers_in(Path::new("C:\\Tools\\Tool"));
        assert_eq!((tool[0].command.as_deref(), tool[0].quiet.as_deref()), (Some("MsiExec.exe /X{1234}"), None));
        assert!(apps.uninstallers_in(Path::new("C:\\Tools\\Tool\\data")).is_empty());
        // Apps made without commands have none to give.
        assert_eq!(InstalledApps::new(vec![app("Only", "D:\\Only")]).uninstallers_in(Path::new("D:\\Only"))[0].quiet, None);
    }

    #[test]
    fn leaves_out_apps_whose_folder_is_gone() {
        let base = temp_folder("apps-on-disk");
        std::fs::create_dir_all(base.join("Kept")).unwrap();
        std::fs::write(base.join("file.exe"), b"x").unwrap();
        let apps = on_disk(vec![
            app("Kept", &base.join("Kept").to_string_lossy()),
            app("Deleted by hand", &base.join("Gone").to_string_lossy()),
            app("A file", &base.join("file.exe").to_string_lossy()),
        ]);
        assert_eq!(apps.iter().map(|a| a.name.as_str()).collect::<Vec<_>>(), ["Kept"]);
        // So a folder of your own above where it was is not refused for it.
        assert!(!InstalledApps::new(apps).holds_app(&key(&base.join("Gone"))));
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn finds_squirrel_apps() {
        let local = temp_folder("squirrel");
        std::fs::create_dir_all(local.join("Discord\\app-1.0.9").join("modules")).unwrap();
        std::fs::write(local.join("Discord\\Update.exe"), b"x").unwrap();
        // Update.exe without app- folders, and app- folders without Update.exe.
        std::fs::create_dir_all(local.join("Other")).unwrap();
        std::fs::write(local.join("Other\\Update.exe"), b"x").unwrap();
        std::fs::create_dir_all(local.join("Third\\app-2")).unwrap();
        let apps = squirrel_apps(&local);
        assert_eq!(apps.len(), 1);
        assert_eq!(apps[0].name, "Discord");
        assert_eq!(apps[0].folder, local.join("Discord"));
        assert!(apps[0].uninstall.as_deref().unwrap().ends_with("Update.exe\" --uninstall"));
        // Squirrel removes the app at once; other uninstallers open first.
        assert!(removes_at_once(apps[0].uninstall.as_deref().unwrap()));
        assert!(!removes_at_once("\"C:\\Program Files\\Tool\\unins000.exe\""));
        assert!(!removes_at_once("MsiExec.exe /X{1234}"));
        assert!(!removes_at_once("\"C:\\Tool\\Update.exe\" --check"));
        std::fs::remove_dir_all(&local).unwrap();
    }

    #[test]
    fn reading_this_pc_does_not_fail() {
        let apps = InstalledApps::read(&crate::layout::Env::current().local);
        for app in apps.all() {
            assert!(app.folder.is_absolute(), "{}", app.folder.display());
        }
    }
}
