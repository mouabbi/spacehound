//! Caches inside app folders. Electron and Chromium apps (Discord, Teams,
//! VS Code, CapCut, Slack) each keep a browser's worth of caches in AppData,
//! often gigabytes, inside a folder that must stay because the app lives
//! there. Each cache found becomes a Caches root named after its app
//! ("CapCut cache"), so Clear caches and the Caches list take it in under
//! every rule the fixed cache roots follow.
//!
//! Only names known to mean "cache" are taken, only where they mean it, and
//! never a folder that keeps data (cookies, Local Storage, IndexedDB). The
//! search reads folder names only, a few levels deep, so it costs a fraction
//! of a second before the scan starts.

use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};

use rayon::prelude::*;

use crate::apps::{InstalledApp, is_installer_cache};
use crate::categories::CategoryId;
use crate::layout::{Env, Layout, Root};
use crate::paths::{key, name, relative};
use crate::sys::is_link;
use crate::t;

/// How far below an app's folder caches are looked for: deep enough for
/// `Zoom\data\WebviewCacheX64\<id>\EBWebView\GPUCache`.
const MAX_DEPTH: usize = 5;
/// Folders looked into per app folder at most, nearest first, so one app
/// folder with thousands of subfolders cannot hold up the scan.
const BUDGET: usize = 300;

/// Never looked into: what apps keep there is data or code, not caches. A
/// folder called `Cache` inside them (`vendor\illuminate\contracts\Cache`,
/// PHP source) is not one.
const NO_DESCEND: &[&str] = &[
    "local storage",
    "indexeddb",
    "session storage",
    "databases",
    "blob_storage",
    "service worker",
    "file system",
    "storage",
    "extensions",
    "extension state",
    "local extension settings",
    "sync data",
    "webstorage",
    "shared_proto_db",
    "node_modules",
    "vendor",
    "site-packages",
    "packages",
    "lib",
    "src",
    "resources",
    "locales",
    "modules",
    "globalstorage",
    "workspacestorage",
];

/// Folders that keep data a browser profile needs: cookies, saved logins,
/// site storage. A candidate holding any of them is a profile, not a cache
/// (CEF apps may name their whole profile `Cache`), and is never cleared whole.
const DATA: &[&str] = &[
    "local storage",
    "indexeddb",
    "session storage",
    "databases",
    "blob_storage",
    "cookies",
    "network",
    "login data",
    "web data",
    "history",
    "preferences",
    "local state",
    "extensions",
    "storage",
    "service worker",
    "file system",
    "sync data",
];

/// Folders found beside a Chromium or Electron profile's caches: a plain
/// `Cache` next to them is that browser's cache.
const CHROMIUM: &[&str] = &[
    "code cache",
    "gpucache",
    "dawncache",
    "dawngraphitecache",
    "dawnwebgpucache",
    "local storage",
    "session storage",
    "network",
    "shared dictionary",
];

/// Crash reporters' folders whose `reports` folder holds old crash reports.
const CRASH: &[&str] = &["crashpad", "crash", "crashreports", "crash_reports", "crash reports"];

/// Words that say where in an app a folder is, not which app it is.
const GENERIC: &[&str] = &[
    "user data",
    "userdata",
    "data",
    "default",
    "profile",
    "profiles",
    "partitions",
    "ebwebview",
    "qtwebengine",
    "cef",
    "webview",
    "webview2",
    "webviewcachex64",
    "app",
    "local",
    "roaming",
    "user",
    "users",
    "temp",
    "tmp",
    "cache",
    "caches",
    "logs",
    "log",
    "shared dictionary",
    "gpupersistentcache",
];

/// Apps whose `logs` folder is what you wrote, not what the app did: chat
/// and IRC clients keep your conversations there. Never taken as a cache,
/// whatever lies beside it.
const KEEPS_LOGS: &[&str] = &[
    "hexchat",
    "xchat",
    "mirc",
    "adiirc",
    "kvirc",
    "irssi",
    "weechat",
    "quassel",
    "quasselirc",
    "konversation",
    "pidgin",
    ".purple",
    "trillian",
    "miranda",
    "miranda ng",
    "thelounge",
    "halloy",
];

/// Folder names whose app goes by another name.
const KNOWN_APPS: &[(&str, &str)] = &[
    ("code", "VS Code"),
    ("obs-studio", "OBS Studio"),
    ("whatsapp", "WhatsApp"),
    ("github desktop", "GitHub Desktop"),
    ("capcut", "CapCut"),
];

/// The folders apps keep their own files in for this account: AppData\Local,
/// Roaming and LocalLow.
pub fn app_data(env: &Env) -> Vec<PathBuf> {
    vec![env.local.clone(), env.roaming.clone(), env.home.join("AppData").join("LocalLow")]
}

/// What a folder called `lower` (lowercase) is, when it is a cache: "cache",
/// "GPU cache", "logs". `parent` is its parent's name, `depth` how far below
/// the app's folder it is (1 for `CapCut\Cache`), and `chromium` whether
/// Chromium's folders lie beside it.
pub fn cache_kind(lower: &str, parent: &str, depth: usize, chromium: bool) -> Option<&'static str> {
    Some(match lower {
        "code cache" => "code cache",
        "gpucache" => "GPU cache",
        "dawncache" => "Dawn cache",
        "dawngraphitecache" => "Dawn graphite cache",
        "dawnwebgpucache" => "WebGPU cache",
        "graphitedawncache" => "graphite cache",
        "grshadercache" => "graphics shader cache",
        "shadercache" => "shader cache",
        "crashdumps" => "crash dumps",
        "reports" if CRASH.contains(&parent) => "crash reports",
        // Plain "cache" is a common word: taken only where it is the app's
        // own cache (`App\Cache`, `Vendor\App\Cache`, `App\User Data\Cache`)
        // or a browser's.
        "cache" if depth == 1 || (depth == 2 && !is_generic(parent)) || parent == "user data" || chromium => "cache",
        // Only an Electron or Chromium app's own logs, beside its profile:
        // elsewhere a "logs" folder may be what you keep (an IRC client's
        // chat logs), and deeper ones a database's journal or a library's
        // source. Those stay with the app's folder, for you to look at.
        "logs" | "log" if depth <= 2 && chromium => "logs",
        _ => return None,
    })
}

/// "CapCut GPU cache" ("Cache GPU de CapCut"): what a cache of `kind` (from
/// [`cache_kind`]) is called in the lists.
pub fn cache_name(app: &str, kind: &str) -> String {
    let kind = match kind {
        "code cache" => t!("appcache.code"),
        "GPU cache" => t!("appcache.gpu"),
        "Dawn cache" => t!("appcache.dawn"),
        "Dawn graphite cache" => t!("appcache.dawn_graphite"),
        "WebGPU cache" => t!("appcache.webgpu"),
        "graphite cache" => t!("appcache.graphite"),
        "graphics shader cache" => t!("appcache.graphics_shader"),
        "shader cache" => t!("appcache.shader"),
        "crash dumps" => t!("appcache.crash_dumps"),
        "crash reports" => t!("appcache.crash_reports"),
        "logs" => t!("appcache.logs"),
        _ => t!("appcache.cache"),
    };
    title(&t!("appcache.name", app = app, kind = kind))
}

/// The name an app goes by, from the folder it keeps its files in (`top`,
/// directly in AppData), the one below it on the way to the cache, and the
/// cache itself.
pub fn app_name(layout: &Layout, top: &Path, below: Option<&Path>, cache: &Path) -> String {
    let apps = layout.apps();
    let top_lower = name(top).to_lowercase();
    if let Some((_, known)) = KNOWN_APPS.iter().find(|(folder, _)| *folder == top_lower) {
        return (*known).to_string();
    }
    // A vendor's folder holding the app's: Bytedance\CapCut, Adobe\Acrobat.
    let below = below.filter(|b| !is_generic(&name(b)));
    for folder in below.into_iter().chain([top]) {
        if let Some(app) = apps.app_at(&key(folder)) {
            return app.name.clone();
        }
    }
    if let Some(below) = below {
        return title(&name(below));
    }
    let named = |p: Option<&Path>, wanted: &str| p.is_some_and(|p| name(p).to_lowercase() == wanted);
    // The same app installed elsewhere: Roaming\discord for Local\Discord.
    if let Some(app) = only_one(apps.all().filter(|app| named(Some(&app.folder), &top_lower))) {
        return app.name.clone();
    }
    // One app of the vendor's installed elsewhere (Program Files\Vendor\Tool),
    // when the way to the cache names its folder: Vendor\User Data\Tool\Cache.
    // A vendor makes many things: LocalLow\Intel\ShaderCache is the graphics
    // driver's, not that of the one Intel app installed.
    if let Some(app) = only_one(apps.all().filter(|app| named(app.folder.parent(), &top_lower))) {
        let app_folder = name(&app.folder).to_lowercase();
        let on_the_way = cache
            .strip_prefix(top)
            .ok()
            .is_some_and(|rest| rest.components().any(|part| part.as_os_str().to_string_lossy().to_lowercase() == app_folder));
        if on_the_way {
            return app.name.clone();
        }
    }
    title(&short_name(&name(top)))
}

/// The app, when every one found is the same app (Windows may list one app twice).
fn only_one<'a>(mut found: impl Iterator<Item = &'a InstalledApp>) -> Option<&'a InstalledApp> {
    let first = found.next()?;
    found.all(|app| app.name == first.name).then_some(first)
}

fn is_generic(folder: &str) -> bool {
    let lower = folder.to_lowercase();
    // An id or a version says nothing either: `mquod0a9rvg230j97lzjbg`,
    // `{2F1A...}`, `7.1.0`. `AndroidStudio2022.1` is a name.
    let digits = folder.chars().filter(char::is_ascii_digit).count();
    let id_like = folder.starts_with('{')
        || (folder.len() > 16 && digits >= 3 && folder.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit()));
    GENERIC.contains(&lower.as_str())
        || CRASH.contains(&lower.as_str())
        || id_like
        || lower.chars().all(|c| c.is_ascii_digit() || c == '.' || c == '-')
}

/// `com.vendor.app` → `app`: reverse-domain folder names say the app last.
fn short_name(folder: &str) -> String {
    let parts: Vec<&str> = folder.split('.').collect();
    let domains = ["com", "io", "org", "net", "dev", "app", "me", "co"];
    if parts.len() >= 3 && domains.contains(&parts[0].to_lowercase().as_str()) {
        let generic = ["setup", "app", "desktop", "client"];
        let last = parts.iter().rev().find(|p| !generic.contains(&p.to_lowercase().as_str())).unwrap_or(&parts[parts.len() - 1]);
        return (*last).to_string();
    }
    folder.to_string()
}

/// First letter up: "discord" → "Discord". Names already capitalised stay.
fn title(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map(|c| c.to_uppercase().collect::<String>() + chars.as_str()).unwrap_or_default()
}

/// One cache found inside an app folder.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Found {
    path: PathBuf,
    /// "CapCut cache".
    name: String,
    /// Where it is inside the app's folder (`Partitions\ui`), to tell two
    /// caches of one app apart. None for the app's own (`App\Cache`).
    within: Option<String>,
    /// The AppData folder the app's folder is in: "Local", "Roaming".
    base: String,
}

/// The caches inside the app folders in `bases` (see [`app_data`]), as named
/// Caches roots. Folders the layout guards are not looked in: sealed ones
/// (browser profiles keep their own fixed cache roots), managed ones (Store
/// apps, Programs), roots of their own, installed apps' program folders,
/// Package Cache, and links.
/// spacehound's own folders in AppData\Local: its saved scans and settings,
/// and the desktop app's WebView2 data (named after its Tauri identifier;
/// a desktop test keeps the two in step).
/// Never offered as caches: the window holds them open while it runs.
pub const OWN_FOLDERS: [&str; 2] = ["spacehound", "io.github.mouabbi.spacehound"];

pub fn discover(layout: &Layout, bases: &[PathBuf]) -> Vec<Root> {
    let programs: HashSet<String> = layout.apps().all().map(|app| key(&app.folder)).collect();
    let mut tops = Vec::new();
    for base in bases {
        let Ok(entries) = fs::read_dir(base) else { continue };
        for entry in entries.flatten() {
            let Ok(md) = entry.metadata() else { continue };
            if !md.is_dir() || is_link(&md) {
                continue;
            }
            let path = entry.path();
            let lower = name(&path).to_lowercase();
            if matches!(lower.as_str(), "temp" | "virtualstore")
                || OWN_FOLDERS.contains(&lower.as_str())
                || !may_look_in(layout, &programs, &key(&path))
            {
                continue;
            }
            tops.push(path);
        }
    }
    let found: Vec<Found> = tops.par_iter().flat_map_iter(|top| caches_in(layout, &programs, top)).collect();
    name_them(found)
}

/// True when the folder may be searched or taken: nothing guards it.
fn may_look_in(layout: &Layout, programs: &HashSet<String>, path_key: &str) -> bool {
    !(layout.is_root(path_key)
        || layout.skip(path_key)
        || layout.is_protected(path_key)
        || layout.is_sealed_in(path_key)
        || layout.managed_by(path_key).is_some()
        || programs.contains(path_key)
        || is_installer_cache(path_key))
}

/// What is directly inside a folder.
struct Listing {
    /// Lowercase names of everything in it.
    names: Vec<String>,
    /// Its subfolders, links left out, with their lowercase names.
    dirs: Vec<(PathBuf, String)>,
}

/// Lists a folder. None when it cannot be read.
fn list(folder: &Path) -> Option<Listing> {
    let entries = fs::read_dir(folder).ok()?;
    let mut names = Vec::new();
    let mut dirs = Vec::new();
    for entry in entries.flatten() {
        let lower = entry.file_name().to_string_lossy().to_lowercase();
        if let Ok(md) = entry.metadata()
            && md.is_dir()
            && !is_link(&md)
        {
            dirs.push((entry.path(), lower.clone()));
        }
        names.push(lower);
    }
    Some(Listing { names, dirs })
}

/// The caches in one app's folder, nearest first.
fn caches_in(layout: &Layout, programs: &HashSet<String>, top: &Path) -> Vec<Found> {
    let mut found = Vec::new();
    let mut queue = VecDeque::from([(top.to_path_buf(), 0usize)]);
    let mut looked = 0;
    while let Some((folder, depth)) = queue.pop_front() {
        if looked == BUDGET {
            break;
        }
        looked += 1;
        let Some(Listing { names, dirs }) = list(&folder) else { continue };
        let parent = name(&folder).to_lowercase();
        let chromium = names.iter().any(|n| CHROMIUM.contains(&n.as_str()));
        for (path, lower) in dirs {
            let depth = depth + 1;
            // Dot-folders (.git) and Squirrel's app-1.2.3 program folders.
            if lower.starts_with('.') || lower.starts_with("app-") || NO_DESCEND.contains(&lower.as_str()) {
                continue;
            }
            let path_key = key(&path);
            if !may_look_in(layout, programs, &path_key) {
                continue;
            }
            let below = path.strip_prefix(top).ok().and_then(|rest| rest.components().next()).map(|c| top.join(c));
            if let Some(kind) = cache_kind(&lower, &parent, depth, chromium)
                && !(kind == "logs" && keeps_logs(top, below.as_deref()))
                && keeps_no_data(&path)
                && !layout.holds_root(&path_key)
            {
                // Not the cache itself: `CapCut\Cache` names no folder below CapCut.
                let below = below.filter(|b| *b != path);
                let within = path.parent().filter(|_| depth > 1).map(|parent| relative(top, parent));
                let base = top.parent().map(name).unwrap_or_default();
                found.push(Found { name: cache_name(&app_name(layout, top, below.as_deref(), &path), kind), path, within, base });
                continue;
            }
            if depth < MAX_DEPTH {
                queue.push_back((path, depth));
            }
        }
    }
    found
}

/// True when the app's folder (`top`, or the vendor's folder and the app's
/// below it) is a chat client's, whose logs are your conversations.
fn keeps_logs(top: &Path, below: Option<&Path>) -> bool {
    [Some(top), below].into_iter().flatten().any(|folder| KEEPS_LOGS.contains(&name(folder).to_lowercase().as_str()))
}

/// True when nothing directly inside the folder is data a profile keeps.
fn keeps_no_data(folder: &Path) -> bool {
    list(folder).is_some_and(|listing| !listing.names.iter().any(|n| DATA.contains(&n.as_str())))
}

/// Gives each cache its root, telling apart caches that would share a name
/// by where they are: "VS Code GPU cache · Partitions\vscode-browser". An
/// app's own cache keeps the plain name, unless an app of the same name in
/// another AppData folder has one too: "Hermes cache · Roaming".
fn name_them(mut found: Vec<Found>) -> Vec<Root> {
    found.sort_by(|a, b| a.path.cmp(&b.path));
    let mut all: HashMap<String, usize> = HashMap::new();
    let mut own: HashMap<String, usize> = HashMap::new();
    for f in &found {
        *all.entry(f.name.to_lowercase()).or_default() += 1;
        if f.within.is_none() {
            *own.entry(f.name.to_lowercase()).or_default() += 1;
        }
    }
    found
        .into_iter()
        .map(|f| {
            let count = |counts: &HashMap<String, usize>| counts.get(&f.name.to_lowercase()).copied().unwrap_or(0);
            let name = match &f.within {
                Some(within) if count(&all) > 1 => format!("{} · {within}", f.name),
                None if count(&own) > 1 => format!("{} · {}", f.name, f.base),
                _ => f.name.clone(),
            };
            Root::named(f.path, CategoryId::Caches, name)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::apps::{InstalledApp, InstalledApps};
    use crate::drives::{Drive, DriveKind};
    use crate::layout::LayoutParts;
    use crate::test_util::temp_folder;
    use std::sync::Arc;

    fn mkdirs(base: &Path, dirs: &[&str]) {
        for dir in dirs {
            fs::create_dir_all(base.join(dir)).unwrap();
        }
    }

    /// A made-up AppData\Local with the given roots, seals and installed apps.
    fn local_layout(base: &Path, local: &Path, extra: Vec<Root>, sealed: Vec<PathBuf>, apps: Vec<InstalledApp>) -> Layout {
        let mut roots = vec![Root::new(local.to_path_buf(), CategoryId::Apps)];
        roots.extend(extra);
        let drive = Drive::new('C', "Windows", "NTFS", DriveKind::System);
        Layout::new(LayoutParts {
            drive,
            home: base.join("home"),
            roots,
            look_only: None,
            skip: vec![],
            protected: vec![],
            managed: vec![(local.join("Packages"), "Store app data.")],
        })
        .seal(sealed)
        .with_apps(Arc::new(InstalledApps::new(apps)))
    }

    fn found(roots: &[Root], local: &Path) -> Vec<(String, String)> {
        let mut out: Vec<(String, String)> = roots.iter().map(|r| (relative(local, &r.path), r.name.clone().unwrap_or_default())).collect();
        out.sort();
        out
    }

    #[test]
    fn cache_names_read_well_in_both_languages() {
        assert_eq!(cache_name("CapCut", "cache"), "CapCut cache");
        assert_eq!(cache_name("VS Code", "GPU cache"), "VS Code GPU cache");
        crate::i18n::scoped(crate::i18n::Lang::Fr, || {
            assert_eq!(cache_name("CapCut", "cache"), "Cache de CapCut");
            assert_eq!(cache_name("VS Code", "GPU cache"), "Cache GPU de VS Code");
            assert_eq!(cache_name("Opera", "logs"), "Journaux d'Opera");
            assert_eq!(cache_name("Edge", "crash reports"), "Rapports de plantage d'Edge");
        });
    }

    #[test]
    fn finds_caches_inside_apps_but_not_their_data() {
        let base = temp_folder("appcaches");
        let local = base.join("Local");
        mkdirs(
            &local,
            &[
                // CapCut: the program, a cache beside its data, a log folder.
                "CapCut\\Apps\\7.1\\cache",
                "CapCut\\User Data\\Cache\\template",
                "CapCut\\User Data\\Local Storage\\leveldb",
                "CapCut\\User Data\\Projects",
                "CapCut\\User Data\\Log",
                // An Electron app: a profile's caches beside its data.
                "discord\\Cache\\Cache_Data",
                "discord\\Code Cache\\js",
                "discord\\GPUCache",
                "discord\\Local Storage\\leveldb",
                "discord\\IndexedDB\\https_discord.com_0.indexeddb.leveldb",
                "discord\\blob_storage\\abc",
                "discord\\Crashpad\\reports",
                "discord\\Crashpad\\attachments",
                // A CEF app naming its whole profile Cache: not a cache.
                "Tool\\CEF\\Cache\\Cache",
                "Tool\\CEF\\Cache\\GPUCache",
                "Tool\\CEF\\Cache\\Local Storage",
                // Source code with a folder called Cache, and a git log.
                "Composer\\vendor\\illuminate\\contracts\\Cache",
                "Agent\\repo\\.git\\logs",
                "Agent\\deep\\deeper\\log",
                // A vendor's folder holding the app's.
                "Bytedance\\CapCut\\cache",
                // Logs that are what you keep: an IRC client's chat logs,
                // an Electron chat client's, and a VPN's own with nothing
                // of Chromium's beside them.
                "HexChat\\logs\\Libera.Chat",
                "TheLounge\\logs",
                "TheLounge\\Local Storage",
                "TheLounge\\GPUCache",
                "ProtonVPN\\Logs",
                // Guarded folders.
                "Packages\\App_1\\LocalCache\\Cache",
                "Browser\\User Data\\Default\\Cache",
                "Browser\\User Data\\Default\\Code Cache",
                "Fixed\\Cache\\f",
            ],
        );
        fs::write(local.join("discord\\GPUCache\\data_0"), b"x").unwrap();
        let apps = vec![InstalledApp { name: "CapCut".into(), folder: local.join("CapCut\\Apps"), uninstall: None }];
        let l = local_layout(
            &base,
            &local,
            vec![Root::named(local.join("Fixed\\Cache"), CategoryId::Caches, "Fixed cache")],
            vec![local.join("Browser\\User Data")],
            apps,
        );
        let roots = discover(&l, std::slice::from_ref(&local));
        assert!(roots.iter().all(|r| r.category == CategoryId::Caches && r.name.is_some()));
        assert_eq!(
            found(&roots, &local),
            vec![
                ("Bytedance\\CapCut\\cache".into(), "CapCut cache · CapCut".into()),
                ("CapCut\\User Data\\Cache".into(), "CapCut cache · User Data".into()),
                ("CapCut\\User Data\\Log".into(), "CapCut logs".into()),
                ("TheLounge\\GPUCache".into(), "TheLounge GPU cache".into()),
                ("Tool\\CEF\\Cache\\Cache".into(), "Tool cache".into()),
                ("Tool\\CEF\\Cache\\GPUCache".into(), "Tool GPU cache".into()),
                ("discord\\Cache".into(), "Discord cache".into()),
                ("discord\\Code Cache".into(), "Discord code cache".into()),
                ("discord\\Crashpad\\reports".into(), "Discord crash reports".into()),
                ("discord\\GPUCache".into(), "Discord GPU cache".into()),
            ]
        );
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn found_caches_are_cleared_but_the_data_beside_them_stays() {
        use crate::browse::{cannot_remove, risky};
        let base = temp_folder("appcaches-clear");
        let local = base.join("Local");
        mkdirs(&local, &["discord\\Cache\\Cache_Data", "discord\\Local Storage\\leveldb"]);
        fs::write(local.join("discord\\Cache\\Cache_Data\\data_1"), vec![0u8; 5000]).unwrap();
        fs::write(local.join("discord\\Local Storage\\leveldb\\000003.log"), b"session").unwrap();
        let l = local_layout(&base, &local, vec![], vec![], vec![]);
        let mut parts_roots = l.roots.clone();
        parts_roots.extend(discover(&l, std::slice::from_ref(&local)));
        let l = crate::test_util::layout(&base, parts_roots, vec![]);
        let cache = local.join("discord\\Cache");
        assert_eq!(l.root_name(&cache), Some("Discord cache"));
        assert_eq!(l.named_root(&cache.join("Cache_Data\\data_1")).map(|r| r.path.clone()), Some(cache.clone()));
        assert!(l.holds_only_named_roots(&key(&local.join("discord"))));

        // Clear caches takes what is inside the cache, and nothing beside it.
        let items = crate::clean::plan(CategoryId::Caches, &[], &l);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].size, 5000, "folders the scan did not list are measured");
        let result = crate::clean::clean(CategoryId::Caches, &items, &l, false, |_, _| {});
        assert_eq!(result.freed, 5000);
        assert!(cache.exists() && !cache.join("Cache_Data").exists());
        assert!(local.join("discord\\Local Storage\\leveldb\\000003.log").exists());

        // The cache as one item may go; so may the folder around it, a
        // leftover of an app no longer installed, cache and all.
        assert_eq!(cannot_remove(&cache, &l), None);
        assert_eq!(risky(&cache, &l), None);
        assert_eq!(cannot_remove(&local.join("discord"), &l), None);
        // Installed, the app's folder stays: its uninstaller removes it.
        let app = InstalledApp { name: "Discord".into(), folder: local.join("discord"), uninstall: None };
        let installed = l.clone().with_apps(Arc::new(InstalledApps::new(vec![app])));
        assert_eq!(cannot_remove(&local.join("discord"), &installed).as_deref(), Some(crate::apps::installed_refusal()));
        assert_eq!(cannot_remove(&cache, &installed), None);

        // Deleting the item empties the folder, which the app needs to find.
        fs::create_dir_all(cache.join("Cache_Data")).unwrap();
        fs::write(cache.join("Cache_Data\\data_2"), b"junk").unwrap();
        fs::write(cache.join("index"), b"junk").unwrap();
        crate::browse::delete_for_good(&cache, CategoryId::Caches, &l).unwrap();
        assert!(cache.is_dir() && fs::read_dir(&cache).unwrap().next().is_none());
        assert!(local.join("discord\\Local Storage\\leveldb\\000003.log").exists());
        // Only as a cache: from another category it is not deleted for good.
        assert!(crate::browse::delete_for_good(&cache, CategoryId::Apps, &l).is_err());
        // Opened from Apps, the cache and what is in it are still removed as caches.
        use crate::browse::removal_category;
        assert_eq!(removal_category(&cache, CategoryId::Apps, &l), CategoryId::Caches);
        assert_eq!(removal_category(&cache.join("Cache_Data"), CategoryId::Apps, &l), CategoryId::Caches);
        assert_eq!(removal_category(&local.join("discord\\Local Storage"), CategoryId::Apps, &l), CategoryId::Apps);
        assert_eq!(removal_category(&local.join("discord"), CategoryId::Apps, &l), CategoryId::Apps);
        assert!(crate::browse::delete_for_good(&local.join("discord"), CategoryId::Caches, &l).is_err());
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn reads_only_a_few_levels_down() {
        let base = temp_folder("appcaches-deep");
        let local = base.join("Local");
        mkdirs(&local, &["Zoom\\data\\WebviewCacheX64\\mquod0a9rvg230j97lzjbg\\EBWebView\\GPUCache", "Deep\\a\\b\\c\\d\\e\\GPUCache"]);
        let l = local_layout(&base, &local, vec![], vec![], vec![]);
        let roots = discover(&l, std::slice::from_ref(&local));
        assert_eq!(
            found(&roots, &local),
            vec![("Zoom\\data\\WebviewCacheX64\\mquod0a9rvg230j97lzjbg\\EBWebView\\GPUCache".into(), "Zoom GPU cache".into())]
        );
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn leaves_spacehounds_own_folders_alone() {
        let base = temp_folder("appcaches-own");
        let local = base.join("Local");
        mkdirs(
            &local,
            &[
                "io.github.mouabbi.spacehound\\EBWebView\\Default\\Cache",
                "io.github.mouabbi.spacehound\\EBWebView\\GPUCache",
                "SpaceHound\\Cache",
                "Other\\EBWebView\\GPUCache",
            ],
        );
        let l = local_layout(&base, &local, vec![], vec![], vec![]);
        let roots = discover(&l, std::slice::from_ref(&local));
        let names: Vec<String> = found(&roots, &local).into_iter().map(|(path, _)| path).collect();
        assert_eq!(names, vec!["Other\\EBWebView\\GPUCache".to_string()]);
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn tells_apart_caches_that_would_share_a_name() {
        let base = temp_folder("appcaches-names");
        let local = base.join("Local");
        let roaming = base.join("Roaming");
        mkdirs(
            &local,
            &[
                "hermes\\cache",
                "Tool\\EBWebView\\GrShaderCache",
                "Tool\\EBWebView\\ShaderCache",
                "Tool\\EBWebView\\Default\\Cache",
                "Tool\\EBWebView\\Default\\Code Cache",
            ],
        );
        mkdirs(&roaming, &["Hermes\\Cache", "Hermes\\Code Cache", "Hermes\\Shared Dictionary\\cache"]);
        let l = local_layout(&base, &local, vec![Root::new(roaming.clone(), CategoryId::Apps)], vec![], vec![]);
        let roots = discover(&l, &[local.clone(), roaming.clone()]);
        let mut names: Vec<String> = roots.iter().filter_map(|r| r.name.clone()).collect();
        names.sort();
        assert_eq!(
            names,
            [
                "Hermes cache · Local",
                "Hermes cache · Roaming",
                "Hermes code cache",
                "Tool cache",
                "Tool code cache",
                "Tool graphics shader cache",
                "Tool shader cache",
            ]
        );
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn leaves_links_alone() {
        let base = temp_folder("appcaches-link");
        let local = base.join("Local");
        let outside = base.join("outside");
        mkdirs(&outside, &["Cache"]);
        mkdirs(&local, &["App"]);
        if !crate::test_util::junction(&local.join("App\\User Data"), &outside) {
            eprintln!("skipped: could not make a junction");
            fs::remove_dir_all(&base).unwrap();
            return;
        }
        let l = local_layout(&base, &local, vec![], vec![], vec![]);
        assert!(discover(&l, std::slice::from_ref(&local)).is_empty());
        fs::remove_dir(local.join("App\\User Data")).unwrap();
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn names_caches_after_their_app() {
        let base = PathBuf::from("C:\\sh-test");
        let local = base.join("Local");
        let apps = vec![
            InstalledApp { name: "Discord".into(), folder: local.join("Discord"), uninstall: None },
            InstalledApp { name: "Adobe Acrobat".into(), folder: base.join("Program Files\\Adobe\\Acrobat DC"), uninstall: None },
        ];
        let l = local_layout(&base, &local, vec![], vec![], apps);
        let roaming = base.join("Roaming");
        let named =
            |top: PathBuf, below: Option<&str>, cache: &str| app_name(&l, &top, below.map(|b| top.join(b)).as_deref(), &top.join(cache));
        assert_eq!(named(roaming.join("discord"), None, "Cache"), "Discord");
        assert_eq!(named(roaming.join("Code"), Some("Partitions"), "Partitions\\x\\GPUCache"), "VS Code");
        assert_eq!(named(local.join("Bytedance"), Some("CapCut"), "CapCut\\cache"), "CapCut");
        assert_eq!(named(local.join("Zoom"), Some("data"), "data\\GPUCache"), "Zoom");
        assert_eq!(named(local.join("com.nousresearch.hermes.setup"), None, "Cache"), "Hermes");
        assert_eq!(named(local.join("electron"), Some("7.1.0"), "7.1.0\\GPUCache"), "Electron");
    }

    #[test]
    fn names_a_vendors_cache_after_one_of_its_apps_only_when_the_way_names_it() {
        let base = PathBuf::from("C:\\sh-test");
        let local = base.join("Local");
        let low = base.join("LocalLow");
        let pf = base.join("Program Files");
        let apps = vec![
            InstalledApp { name: "Intel® HAXM".into(), folder: pf.join("Intel\\HAXM"), uninstall: None },
            InstalledApp { name: "Pixel Studio".into(), folder: pf.join("Pixels\\Studio"), uninstall: None },
            InstalledApp { name: "Adobe Acrobat".into(), folder: pf.join("Adobe\\Acrobat DC"), uninstall: None },
            InstalledApp { name: "Adobe Photoshop".into(), folder: pf.join("Adobe\\Photoshop"), uninstall: None },
        ];
        let l = local_layout(&base, &local, vec![], vec![], apps);
        let named = |top: PathBuf, cache: &str| app_name(&l, &top, None, &top.join(cache));
        // The graphics driver's shader cache is not the one Intel app's.
        assert_eq!(named(low.join("Intel"), "ShaderCache"), "Intel");
        assert_eq!(named(local.join("Pixels"), "User Data\\Studio\\Cache"), "Pixel Studio");
        assert_eq!(named(local.join("Pixels"), "User Data\\Cache"), "Pixels");
        // Two of the vendor's apps: which one is unknown.
        assert_eq!(named(local.join("Adobe"), "User Data\\Photoshop\\Cache"), "Adobe");
    }

    #[test]
    fn knows_what_a_cache_folder_is() {
        assert_eq!(cache_kind("cache", "capcut", 1, false), Some("cache"));
        assert_eq!(cache_kind("cache", "user data", 2, false), Some("cache"));
        assert_eq!(cache_kind("cache", "default", 3, true), Some("cache"));
        assert_eq!(cache_kind("cache", "contracts", 4, false), None);
        assert_eq!(cache_kind("cache", "capcut", 2, false), Some("cache"), r"Bytedance\CapCut\cache");
        assert_eq!(cache_kind("cache", "data", 2, false), None);
        assert_eq!(cache_kind("reports", "crashpad", 2, false), Some("crash reports"));
        assert_eq!(cache_kind("reports", "labcenter", 1, false), None);
        assert_eq!(cache_kind("logs", "code", 1, true), Some("logs"));
        assert_eq!(cache_kind("logs", "hexchat", 1, false), None, "an IRC client's chat logs");
        assert_eq!(cache_kind("logs", "protonvpn", 1, false), None);
        assert_eq!(cache_kind("log", "psr", 3, false), None);
        assert_eq!(cache_kind("local storage", "default", 3, true), None);
        assert_eq!(cache_kind("cachestorage", "service worker", 4, true), None);
    }

    /// Reads this PC's AppData the way a scan does, and says how long it took.
    #[test]
    fn discovering_this_pc_is_quick_and_stays_out_of_guarded_folders() {
        let drive = Drive::new(crate::drives::system_letter(), "Windows", "NTFS", DriveKind::System);
        let started = std::time::Instant::now();
        let l = crate::layout::layout_for(&drive);
        let took = started.elapsed();
        let named: Vec<&Root> = l.roots_of(CategoryId::Caches).filter(|r| r.name.is_some()).collect();
        eprintln!("layout with {} named cache roots in {took:?}", named.len());
        let (mut parts, sealed) = crate::layout::parts_for(&drive, &Env::current());
        parts.roots.retain(|r| r.path.exists());
        let before = Layout::new(parts).seal(sealed).with_apps(crate::apps::installed());
        let started = std::time::Instant::now();
        let again = discover(&before, &app_data(&Env::current()));
        eprintln!("discovery alone: {} in {:?}", again.len(), started.elapsed());
        if std::env::var_os("SPACEHOUND_LIST_CACHES").is_some() {
            for root in &named {
                eprintln!("  {} = {}", root.name.as_deref().unwrap_or(""), root.path.display());
            }
        }
        // No cache inside another: clearing and measuring would count it twice.
        let caches: Vec<String> = l.roots_of(CategoryId::Caches).map(|r| key(&r.path)).collect();
        for inner in &caches {
            assert!(!caches.iter().any(|outer| crate::paths::inside(inner, outer)), "{inner}");
        }
        for root in &named {
            let k = key(&root.path);
            assert!(!l.is_sealed_in(&k) && l.managed_by(&k).is_none(), "{}", root.path.display());
            assert!(!l.holds_root(&k), "{}", root.path.display());
            assert_eq!(crate::browse::risky(&root.path.join("f_0001"), &l), None, "{}", root.path.display());
        }
    }
}
