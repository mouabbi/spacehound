//! Labels: what an item probably is, from its name, where it lives and when
//! it was last used. Deliberately conservative.

use std::path::Path;

use serde::Serialize;

use crate::apps::{INSTALLED_REASON, INSTALLED_TAG, INSTALLER_CACHE_REASON, InstalledApps, is_installer_cache};
use crate::categories::CategoryId;
use crate::layout::DRIVE_MANAGED;
use crate::paths::{key, name};
use crate::scan::Item;

/// junk:   rebuilds by itself or is a leftover; removing it loses nothing.
/// unused: probably not needed any more; your call.
/// yours:  your data, in use; shown for context only.
/// system: Windows or a tool manages it; leave it to them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Verdict {
    Junk,
    Unused,
    Yours,
    System,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UsageKind {
    /// The file was read after it last changed. Only when Windows keeps
    /// last-access times, which most PCs no longer do.
    Opened,
    /// The last change: a file's modified time, or for a folder the newest
    /// modified time of anything inside it.
    Changed,
    /// A program inside this folder was started then, later than anything
    /// in it changed. Windows records that for programs started from
    /// Explorer, the Start menu or the taskbar.
    AppOpened,
    /// Only the folder's own modified time is known, as what is inside was
    /// not measured yet. It moves only when something is added or taken out,
    /// so it never makes a folder "unused" on its own.
    FolderOnly,
}

impl UsageKind {
    /// "opened", "app opened", "changed": for "opened 3 days ago".
    pub fn verb(self) -> &'static str {
        match self {
            UsageKind::Opened => "opened",
            UsageKind::AppOpened => "app opened",
            UsageKind::Changed | UsageKind::FolderOnly => "changed",
        }
    }

    /// "not opened", "app not opened", "not touched": for "not touched in 2 years".
    pub fn not_verb(self) -> &'static str {
        match self {
            UsageKind::Opened => "not opened",
            UsageKind::AppOpened => "app not opened",
            UsageKind::Changed | UsageKind::FolderOnly => "not touched",
        }
    }

    /// True when the time says how long something has gone unused.
    pub fn telling(self) -> bool {
        self != UsageKind::FolderOnly
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Usage {
    /// Milliseconds since 1970.
    pub at: i64,
    pub kind: UsageKind,
}

impl Usage {
    /// "app opened 3 days ago", "changed today".
    pub fn text(&self, now: i64) -> String {
        format!("{} {}", self.kind.verb(), ago(now - self.at))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Label {
    pub verdict: Verdict,
    /// Short, lowercase reason, e.g. "rebuilds with npm install".
    pub reason: String,
}

impl Label {
    /// The tag beside an item, the same in both apps: "junk", "unused",
    /// "system", "installed app", or nothing for your own things. An app
    /// installed in AppData is not Windows': it is yours to uninstall.
    pub fn tag(&self) -> &'static str {
        match self.verdict {
            Verdict::System if self.reason == INSTALLED_REASON => INSTALLED_TAG,
            Verdict::Junk => "junk",
            Verdict::Unused => "unused",
            Verdict::System => "system",
            Verdict::Yours => "",
        }
    }
}

/// A reason without the words its tag already says: "uninstall it in
/// settings › apps or with its own uninstaller" beside an "installed app" tag.
pub fn after_tag<'a>(reason: &'a str, tag: &str) -> &'a str {
    reason.strip_prefix(tag).and_then(|rest| rest.strip_prefix(" · ")).filter(|_| !tag.is_empty()).unwrap_or(reason)
}

fn label(verdict: Verdict, reason: impl Into<String>) -> Label {
    Label { verdict, reason: reason.into() }
}

const DAY: i64 = 24 * 3600 * 1000;

pub fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

/// "3 days", "7 months", "2 years".
pub fn age(ms: i64) -> String {
    let days = ms.max(0) / DAY;
    if days < 1 {
        return "today".into();
    }
    let plural = |n: i64, unit: &str| format!("{n} {unit}{}", if n == 1 { "" } else { "s" });
    if days < 30 {
        return plural(days, "day");
    }
    let months = (days as f64 / 30.4) as i64;
    if months < 12 {
        return plural(months, "month");
    }
    plural(days / 365, "year")
}

/// "today", "3 days ago".
pub fn ago(ms: i64) -> String {
    let text = age(ms);
    if text == "today" { text } else { format!("{text} ago") }
}

/// Compact age for a column: "3d", "7mo", "2y".
pub fn short_age(ms: i64) -> String {
    let days = ms.max(0) / DAY;
    if days < 1 {
        "today".into()
    } else if days < 30 {
        format!("{days}d")
    } else if days < 365 {
        format!("{}mo", (days as f64 / 30.4) as i64)
    } else {
        format!("{}y", days / 365)
    }
}

pub(crate) const BUILD_CACHES: &[&str] = &[
    ".next",
    ".nuxt",
    ".turbo",
    ".parcel-cache",
    ".svelte-kit",
    ".angular",
    ".expo",
    "__pycache__",
    ".pytest_cache",
    ".mypy_cache",
    ".ruff_cache",
    ".gradle",
    ".dart_tool",
    ".vs",
];
const INSTALLERS: &[&str] = &["msi", "msix", "msixbundle", "appx", "appxbundle", "iso", "dmg", "pkg", "deb", "rpm"];
const ARCHIVES: &[&str] = &["zip", "tar", "gz", "tgz", "rar", "7z", "bz2", "xz"];

fn extension(lower_name: &str) -> &str {
    lower_name.rsplit_once('.').map(|(_, ext)| ext).unwrap_or("")
}

/// Folders that are one thing as far as you are concerned: a culprit search
/// stops at them instead of digging into their insides.
pub fn is_whole(path: &Path) -> bool {
    let lower = name(path).to_lowercase();
    lower == "node_modules"
        || BUILD_CACHES.contains(&lower.as_str())
        || matches!(extension(&lower), "vhdx" | "vhd" | "vmdk" | "qcow2" | "iso")
}

fn is_screen_capture(lower_name: &str) -> bool {
    ["screenshot", "screen recording", "screen shot", "capture", "recording"].iter().any(|p| lower_name.starts_with(p))
}

/// What a piece of System data is, and how to shrink it when there is a way.
fn system_reason(p: &str) -> &'static str {
    let ends = |s: &str| p.ends_with(s);
    if ends("\\hiberfil.sys") {
        "hibernation file · powercfg /h off (as administrator) removes it"
    } else if ends("\\pagefile.sys") {
        "page file · windows sizes it itself"
    } else if ends("\\swapfile.sys") {
        "swap file for store apps · windows manages it"
    } else if ends("\\windows.old") {
        "previous windows install · settings › system › storage › temporary files removes it"
    } else if ends("\\$windows.~bt") || ends("\\$windows.~ws") || ends("\\$getcurrent") {
        "leftovers from a windows upgrade · disk cleanup removes them"
    } else if p.contains("\\dumpstack.log") {
        "crash log · windows manages it"
    } else if p.contains("\\users\\") {
        "another account on this pc · sign in as them to clean it up"
    } else if p.contains("\\ntuser") {
        "your account's settings · windows needs it"
    } else {
        "managed by windows"
    }
}

/// Program Files and Store app folders at the top of any drive, and
/// everything inside them: what they are and who to ask.
fn drive_managed(p: &str) -> Option<&'static str> {
    let rest = p.get(1..)?.strip_prefix(":\\")?;
    let top = rest.split('\\').next()?;
    // The first two are Program Files and Program Files (x86).
    let i = DRIVE_MANAGED.iter().position(|d| d.eq_ignore_ascii_case(top))?;
    Some(if i < 2 {
        "installed program · uninstall it in settings › apps"
    } else {
        "store apps · windows manages them; move or uninstall them in settings › apps"
    })
}

/// Decides what an item probably is, knowing the apps installed on this PC.
pub fn classify(item: &Item, category: CategoryId, usage: Option<&Usage>, now: i64) -> Label {
    classify_with(item, category, usage, now, &crate::apps::installed())
}

/// [`classify`] with the installed apps given.
pub fn classify_with(item: &Item, category: CategoryId, usage: Option<&Usage>, now: i64, apps: &InstalledApps) -> Label {
    let p = key(&item.path);
    let lower = name(&item.path).to_lowercase();
    let ext = extension(&lower);
    // A folder's own date alone says nothing about what is inside.
    let usage = usage.filter(|u| u.kind.telling());
    let since = usage.map(|u| now - u.at);
    let verb = |u: &Usage| u.kind.not_verb();
    let untouched = match (usage, since) {
        (Some(u), Some(s)) if s > 30 * DAY => format!(" · {} in {}", verb(u), age(s)),
        _ => String::new(),
    };

    match category {
        CategoryId::System => return label(Verdict::System, drive_managed(&p).unwrap_or_else(|| system_reason(&p))),
        CategoryId::Trash => return label(Verdict::Junk, "already in the recycle bin"),
        CategoryId::Caches if p.contains("\\temp\\") || p.ends_with("\\temp") => {
            return label(Verdict::Junk, "temporary file · safe to delete when no app is using it");
        }
        CategoryId::Caches if lower == "logs" || lower == "log" => {
            return label(Verdict::Junk, "logs · apps write new ones as they run");
        }
        CategoryId::Caches if lower == "crashdumps" || lower == "reports" || ext == "dmp" => {
            return label(Verdict::Junk, "crash reports · only useful to the app's makers");
        }
        CategoryId::Caches => return label(Verdict::Junk, "cache · apps rebuild it when they need it"),
        _ => {}
    }
    if let Some(reason) = drive_managed(&p) {
        return label(Verdict::System, reason);
    }
    // Before the installed apps, whose words would repeat the refusal these
    // folders get as a whole: everything in them is an installed program.
    if p.contains("\\program files\\") || p.contains("\\program files (x86)\\") || p.contains("\\appdata\\local\\programs\\") {
        return label(Verdict::System, "installed program · uninstall it in settings › apps");
    }
    // Installers run their own copy there again to repair or uninstall.
    if is_installer_cache(&p) {
        return label(Verdict::System, INSTALLER_CACHE_REASON);
    }
    // An app installed in AppData (CapCut, Discord) goes with its uninstaller;
    // what is inside it, like its cache, is labelled as usual. A folder that
    // only holds apps is not one: its refusal says why it stays.
    if item.dir && apps.app_at(&p).is_some() {
        return label(Verdict::System, INSTALLED_REASON);
    }

    // Things that rebuild themselves.
    if lower == "node_modules" {
        return label(Verdict::Junk, format!("rebuilds with npm install{untouched}"));
    }
    if BUILD_CACHES.contains(&lower.as_str()) && item.dir {
        return label(Verdict::Junk, format!("build cache · rebuilds itself{untouched}"));
    }
    if p.contains("\\.cargo\\registry\\") || p.ends_with("\\.cargo\\registry") {
        return label(Verdict::Junk, "cargo's download cache · fetched again when needed");
    }
    // Projects hard-link their packages from it: deleting it frees little
    // while they still use it, and pnpm knows which ones no project uses.
    if p.ends_with("\\pnpm\\store") || p.contains("\\pnpm\\store\\") || lower == ".pnpm-store" || p.contains("\\.pnpm-store\\") {
        return label(Verdict::System, "pnpm's package store · pnpm store prune removes what no project uses");
    }
    if p.contains("\\.nuget\\packages") {
        return label(Verdict::Junk, "nuget package cache · restored on the next build");
    }
    if p.contains("\\steamapps\\shadercache") {
        return label(Verdict::Junk, "shader cache · steam rebuilds it");
    }

    // Installers and leftovers.
    if !item.dir && INSTALLERS.contains(&ext) {
        return label(Verdict::Junk, format!("installer · not needed once installed{untouched}"));
    }
    if !item.dir && ext == "exe" && p.contains("\\downloads\\") && (lower.contains("setup") || lower.contains("install")) {
        return label(Verdict::Junk, format!("installer · not needed once installed{untouched}"));
    }

    // Things a tool owns; deleting them by hand breaks the tool.
    if p.contains("\\docker\\wsl") || lower == "docker_data.vhdx" {
        return label(Verdict::System, "docker's disk · shrink it with docker system prune");
    }
    if ext == "vhdx" && p.contains("\\packages\\") {
        return label(Verdict::System, "a wsl linux disk · wsl --unregister removes the distro, or clean inside linux");
    }
    if matches!(ext, "vhdx" | "vhd" | "vmdk" | "qcow2") && !item.dir {
        return label(Verdict::System, "virtual machine disk · remove it from the app that made it");
    }
    if p.contains("\\.ollama\\models") {
        return label(Verdict::System, "local ai models · remove with ollama rm");
    }
    if p.contains("\\scoop\\apps") || p.contains("\\scoop\\cache") {
        return label(Verdict::System, "scoop manages this · scoop cleanup * removes old versions");
    }
    if p.contains("\\.rustup\\toolchains") {
        return label(Verdict::System, "rustup manages this · rustup toolchain uninstall removes one");
    }
    if p.contains("\\appdata\\local\\packages\\") {
        return label(Verdict::System, "store app data · reset or uninstall the app in settings › apps");
    }

    // Probably not needed, but yours to decide.
    if matches!(lower.as_str(), "target" | "dist" | "build" | "out" | "obj") && item.dir && p.matches('\\').count() > 3 {
        return label(Verdict::Unused, format!("build output · rebuilds from source{untouched}"));
    }
    if matches!(lower.as_str(), ".venv" | "venv" | "env") && item.dir {
        return label(Verdict::Unused, format!("python environment · recreate with pip install{untouched}"));
    }
    if p.contains("\\apple\\mobilesync\\backup") {
        return label(Verdict::Unused, format!("iphone or ipad backup{untouched}"));
    }
    if !item.dir && ARCHIVES.contains(&ext) && p.contains("\\downloads\\") {
        return label(Verdict::Unused, format!("downloaded archive{untouched}"));
    }
    if let Some(s) = since
        && is_screen_capture(&lower)
        && s > 14 * DAY
    {
        return label(Verdict::Unused, format!("screen capture from {}", ago(s)));
    }

    // Nothing about the name says junk; fall back to how long it has sat there.
    if let (Some(u), Some(s)) = (usage, since) {
        if s > 365 * DAY {
            return label(Verdict::Unused, format!("{} in {}", verb(u), age(s)));
        }
        if s > 180 * DAY && (category == CategoryId::Videos || p.contains("\\downloads\\")) {
            return label(Verdict::Unused, format!("{} in {}", verb(u), age(s)));
        }
        return label(Verdict::Yours, format!("{} {}", u.kind.verb(), ago(s)));
    }
    label(Verdict::Yours, "")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn item(path: &str, dir: bool) -> Item {
        Item { path: PathBuf::from(path), size: 1, dir }
    }

    fn verdict(path: &str, dir: bool, category: CategoryId) -> Verdict {
        classify(&item(path, dir), category, None, now_ms()).verdict
    }

    #[test]
    fn rebuildable_things_are_junk() {
        use CategoryId::*;
        assert_eq!(verdict("C:\\Users\\mo\\code\\app\\node_modules", true, Documents), Verdict::Junk);
        assert_eq!(verdict("C:\\Users\\mo\\Downloads\\VSCodeSetup.exe", false, Documents), Verdict::Junk);
        assert_eq!(verdict("C:\\Users\\mo\\Downloads\\tool.msi", false, Documents), Verdict::Junk);
        assert_eq!(verdict("C:\\Users\\mo\\AppData\\Local\\Temp\\x", true, Caches), Verdict::Junk);
    }

    #[test]
    fn tools_own_their_folders() {
        use CategoryId::*;
        assert_eq!(verdict("C:\\Program Files\\App", true, Apps), Verdict::System);
        assert_eq!(verdict("C:\\Users\\mo\\AppData\\Local\\Docker\\wsl\\disk\\docker_data.vhdx", false, Developer), Verdict::System);
        assert_eq!(verdict("C:\\pagefile.sys", false, System), Verdict::System);
    }

    #[test]
    fn says_what_a_cache_holds() {
        use CategoryId::*;
        let reason = |path: &str, dir: bool| classify(&item(path, dir), Caches, None, now_ms()).reason;
        assert_eq!(reason(r"C:\Users\mo\AppData\Roaming\Code\logs", true), "logs · apps write new ones as they run");
        assert_eq!(
            reason(r"C:\Users\mo\AppData\Roaming\discord\Crashpad\reports", true),
            "crash reports · only useful to the app's makers"
        );
        assert_eq!(
            reason(r"C:\Users\mo\AppData\Local\CrashDumps\Discord.exe.1.dmp", false),
            "crash reports · only useful to the app's makers"
        );
        assert_eq!(reason(r"C:\Users\mo\AppData\Local\CapCut\User Data\Cache", true), "cache · apps rebuild it when they need it");
        // pnpm's store is shared by projects: pnpm itself says what may go.
        let store = classify(&item(r"C:\Users\mo\AppData\Local\pnpm\store", true), Developer, None, now_ms());
        assert_eq!(store.verdict, Verdict::System);
        assert!(store.reason.contains("pnpm store prune"));
        assert_eq!(verdict(r"C:\Users\mo\.pnpm-store", true, Developer), Verdict::System);
    }

    #[test]
    fn program_and_store_folders_are_system_on_every_drive() {
        use CategoryId::*;
        assert_eq!(verdict("D:\\Program Files", true, Apps), Verdict::System);
        assert_eq!(verdict("D:\\Program Files (x86)\\Game\\node_modules", true, Apps), Verdict::System);
        assert_eq!(verdict("E:\\WindowsApps", true, Documents), Verdict::System);
        assert_eq!(verdict("E:\\WpSystem\\S-1-5-21\\AppData", true, Documents), Verdict::System);
        assert_eq!(verdict("E:\\ModifiableWindowsApps", true, Documents), Verdict::System);
        assert_eq!(verdict("E:\\Backups\\Program Files", true, Documents), Verdict::Yours);
    }

    #[test]
    fn age_decides_the_rest() {
        let old = Usage { at: now_ms() - 400 * DAY, kind: UsageKind::Changed };
        let fresh = Usage { at: now_ms() - 2 * DAY, kind: UsageKind::Opened };
        let doc = item("C:\\Users\\mo\\Documents\\thesis", true);
        assert_eq!(classify(&doc, CategoryId::Documents, Some(&old), now_ms()).verdict, Verdict::Unused);
        let label = classify(&doc, CategoryId::Documents, Some(&fresh), now_ms());
        assert_eq!(label.verdict, Verdict::Yours);
        assert_eq!(label.reason, "opened 2 days ago");
    }

    #[test]
    fn a_folder_date_alone_never_makes_it_unused() {
        let doc = item(r"C:\Users\mo\Documents\thesis", true);
        let own = Usage { at: now_ms() - 800 * DAY, kind: UsageKind::FolderOnly };
        let label = classify(&doc, CategoryId::Documents, Some(&own), now_ms());
        assert_eq!(label, Label { verdict: Verdict::Yours, reason: String::new() });
        let video = item(r"C:\Users\mo\Videos\Screen Recording 1", true);
        assert_eq!(classify(&video, CategoryId::Videos, Some(&own), now_ms()).verdict, Verdict::Yours);
    }

    #[test]
    fn a_recently_opened_app_is_not_unused() {
        let ran = Usage { at: now_ms() - 3 * DAY, kind: UsageKind::AppOpened };
        let app = item(r"D:\Tools\Editor", true);
        let label = classify(&app, CategoryId::Documents, Some(&ran), now_ms());
        assert_eq!(label, Label { verdict: Verdict::Yours, reason: "app opened 3 days ago".into() });
        assert_eq!(ran.text(now_ms()), "app opened 3 days ago");
        let long_ago = Usage { at: now_ms() - 400 * DAY, kind: UsageKind::AppOpened };
        assert_eq!(classify(&app, CategoryId::Documents, Some(&long_ago), now_ms()).reason, "app not opened in 1 year");
    }

    #[test]
    fn installed_app_folders_are_system_but_not_what_is_inside() {
        use crate::apps::InstalledApp;
        let local = r"C:\Users\mo\AppData\Local";
        let apps = InstalledApps::new(vec![
            InstalledApp { name: "CapCut".into(), folder: PathBuf::from(format!(r"{local}\CapCut\Apps")), uninstall: None },
            InstalledApp { name: "Code".into(), folder: PathBuf::from(format!(r"{local}\Programs\Code")), uninstall: None },
        ]);
        let old = Usage { at: now_ms() - 800 * DAY, kind: UsageKind::Changed };
        let label = |path: &str, dir: bool| classify_with(&item(path, dir), CategoryId::Apps, Some(&old), now_ms(), &apps);
        assert_eq!(label(&format!(r"{local}\CapCut"), true), Label { verdict: Verdict::System, reason: INSTALLED_REASON.into() });
        assert_eq!(label(&format!(r"{local}\CapCut"), true).tag(), "installed app");
        assert_eq!(label(&format!(r"{local}\CapCut\Apps"), true).verdict, Verdict::System);
        // The folder above, which holds it and more, is not the app.
        assert_eq!(label(local, true).verdict, Verdict::Unused);
        // In AppData\Local\Programs it is an installed program, as its refusal says.
        assert_eq!(label(&format!(r"{local}\Programs\Code"), true).reason, "installed program · uninstall it in settings › apps");
        // Its cache is labelled like any folder.
        assert_eq!(label(&format!(r"{local}\CapCut\User Data"), true).verdict, Verdict::Unused);
        assert_eq!(label(&format!(r"{local}\Old App"), true).verdict, Verdict::Unused);
    }

    #[test]
    fn tags_say_what_the_label_is() {
        let tag = |verdict, reason: &str| Label { verdict, reason: reason.into() }.tag();
        assert_eq!(tag(Verdict::Junk, "cache"), "junk");
        assert_eq!(tag(Verdict::Unused, ""), "unused");
        assert_eq!(tag(Verdict::System, "managed by windows"), "system");
        assert_eq!(tag(Verdict::System, INSTALLED_REASON), "installed app");
        assert_eq!(tag(Verdict::Yours, "changed today"), "");
        // What the tag says is not said again beside it.
        assert_eq!(after_tag(INSTALLED_REASON, "installed app"), "uninstall it in settings › apps or with its own uninstaller");
        assert_eq!(after_tag("cache · apps rebuild it", "junk"), "cache · apps rebuild it");
        assert_eq!(after_tag("installed app", "installed app"), "installed app");
        assert_eq!(after_tag(" · x", ""), " · x");
    }

    #[test]
    fn ages_read_well() {
        assert_eq!(age(0), "today");
        assert_eq!(age(3 * DAY), "3 days");
        assert_eq!(age(220 * DAY), "7 months");
        assert_eq!(short_age(800 * DAY), "2y");
    }
}
