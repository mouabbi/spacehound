//! Finding something in the list on screen: by a piece of its name, by what
//! kind of thing it is, and in another order than largest first. Done on
//! this side, not in the page, so the list the window may act on is exactly
//! the one it shows, and items past the first screenful are found too.

use std::cmp::Reverse;
use std::collections::HashMap;
use std::path::PathBuf;

use serde::Serialize;
use spacehound_core::classify::Usage;
use spacehound_core::scan::Item;
use spacehound_core::t;

/// The order of the list.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Sort {
    /// Largest first, as measured.
    #[default]
    Size,
    /// Longest unused first; items with no telling date come last.
    Used,
    /// By name, A to Z.
    Name,
}

impl Sort {
    pub const ALL: [Sort; 3] = [Sort::Size, Sort::Used, Sort::Name];

    pub fn label(self) -> &'static str {
        match self {
            Sort::Size => t!("find.size"),
            Sort::Used => t!("find.last_used"),
            Sort::Name => t!("find.name"),
        }
    }

    pub fn parse(text: &str) -> Result<Sort, String> {
        Sort::ALL.into_iter().find(|s| id_of(s) == text).ok_or_else(|| t!("refuse.unknown_order", order = text))
    }
}

/// What kind of thing an item is, for the chips above the list.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Videos,
    Archives,
    Installers,
    DiskImages,
    Folders,
}

const VIDEOS: &[&str] = &["mp4", "mkv", "mov", "avi", "wmv", "webm", "m4v", "flv", "mpg", "mpeg", "m2ts", "mts", "3gp", "vob"];
const ARCHIVES: &[&str] = &["zip", "7z", "rar", "tar", "gz", "tgz", "bz2", "xz", "zst", "cab", "lz", "lzma"];
const INSTALLERS: &[&str] = &["exe", "msi", "msix", "msixbundle", "appx", "appxbundle", "pkg", "deb", "rpm"];
const DISK_IMAGES: &[&str] = &["iso", "img", "vhd", "vhdx", "vmdk", "qcow2", "vdi", "dmg", "wim", "esd"];

impl Kind {
    pub const ALL: [Kind; 5] = [Kind::Videos, Kind::Archives, Kind::Installers, Kind::DiskImages, Kind::Folders];

    pub fn label(self) -> &'static str {
        match self {
            Kind::Videos => t!("find.videos"),
            Kind::Archives => t!("find.archives"),
            Kind::Installers => t!("find.installers"),
            Kind::DiskImages => t!("find.disk_images"),
            Kind::Folders => t!("find.folders"),
        }
    }

    pub fn parse(text: &str) -> Result<Kind, String> {
        Kind::ALL.into_iter().find(|k| id_of(k) == text).ok_or_else(|| t!("refuse.unknown_kind", kind = text))
    }

    /// True when the item is this kind: a file by its extension, or a folder.
    pub fn of(self, item: &Item) -> bool {
        if self == Kind::Folders {
            return item.dir;
        }
        if item.dir {
            return false;
        }
        let name = item.path.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
        let Some((_, ext)) = name.rsplit_once('.') else { return false };
        let list = match self {
            Kind::Videos => VIDEOS,
            Kind::Archives => ARCHIVES,
            Kind::Installers => INSTALLERS,
            Kind::DiskImages => DISK_IMAGES,
            Kind::Folders => return false,
        };
        list.contains(&ext)
    }
}

/// The id the window uses for a sort or a kind ("disk_images").
pub(super) fn id_of<T: Serialize>(value: &T) -> String {
    serde_json::to_value(value).ok().and_then(|v| v.as_str().map(str::to_string)).unwrap_or_default()
}

/// Longest search the window may send: a name, not a document.
const LONGEST_QUERY: usize = 200;

/// What the list on screen is narrowed to, and its order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Find {
    /// A piece of the name, as typed.
    pub query: String,
    pub sort: Sort,
    /// Any of these kinds; none means every kind.
    pub kinds: Vec<Kind>,
}

impl Find {
    /// Reads what the window sent.
    pub fn parse(query: &str, sort: &str, kinds: &[String]) -> Result<Find, String> {
        let mut parsed = Vec::new();
        for kind in kinds {
            let kind = Kind::parse(kind)?;
            if !parsed.contains(&kind) {
                parsed.push(kind);
            }
        }
        Ok(Find { query: query.chars().take(LONGEST_QUERY).collect(), sort: Sort::parse(sort)?, kinds: parsed })
    }

    /// True when the list is narrowed, so some items may be left out.
    pub fn narrows(&self) -> bool {
        !self.query.trim().is_empty() || !self.kinds.is_empty()
    }

    /// Forgets the search and the kinds, keeping the order: a new list is
    /// shown whole.
    pub fn reset(&mut self) {
        self.query.clear();
        self.kinds.clear();
    }

    /// True when an item, shown under `name`, is kept: its name holds the
    /// search, whatever the case, and it is one of the kinds asked for.
    pub fn keeps(&self, item: &Item, name: &str) -> bool {
        let query = self.query.trim().to_lowercase();
        (query.is_empty() || name.to_lowercase().contains(&query)) && (self.kinds.is_empty() || self.kinds.iter().any(|k| k.of(item)))
    }
}

/// Puts a list in the order asked for. `name` is what each item is shown
/// as; `usage` holds the dates known so far. The sort is stable, so items
/// that tie stay largest first.
pub fn sort(items: &mut [Item], by: Sort, usage: &HashMap<PathBuf, Usage>, name: impl Fn(&Item) -> String) {
    match by {
        Sort::Size => items.sort_by_key(|i| Reverse(i.size)),
        // No telling date sorts last: it is not known to be unused.
        Sort::Used => items.sort_by_key(|i| usage.get(&i.path).filter(|u| u.kind.telling()).map_or(i64::MAX, |u| u.at)),
        Sort::Name => items.sort_by_cached_key(|i| name(i).to_lowercase()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use spacehound_core::classify::UsageKind;

    fn file(path: &str, size: u64) -> Item {
        Item { path: PathBuf::from(path), size, dir: false }
    }

    fn folder(path: &str, size: u64) -> Item {
        Item { path: PathBuf::from(path), size, dir: true }
    }

    fn names(items: &[Item]) -> Vec<String> {
        items.iter().map(|i| i.path.file_name().unwrap().to_string_lossy().into_owned()).collect()
    }

    #[test]
    fn tells_kinds_by_extension_and_folders_apart() {
        assert!(Kind::Videos.of(&file(r"C:\Users\mo\Videos\Trip.MP4", 1)));
        assert!(Kind::Archives.of(&file(r"C:\Users\mo\Downloads\backup.tar.gz", 1)));
        assert!(Kind::Installers.of(&file(r"C:\Users\mo\Downloads\SteamSetup.exe", 1)));
        assert!(Kind::Installers.of(&file(r"C:\Users\mo\Downloads\node-v20.msi", 1)));
        assert!(Kind::DiskImages.of(&file(r"C:\Users\mo\Downloads\Win11.iso", 1)));
        assert!(Kind::DiskImages.of(&file(r"C:\wsl\ext4.vhdx", 1)));
        assert!(Kind::Folders.of(&folder(r"C:\Users\mo\Videos", 1)));
        // A folder named like a file is a folder, not a video.
        assert!(!Kind::Videos.of(&folder(r"C:\Users\mo\clips.mp4", 1)));
        assert!(!Kind::Folders.of(&file(r"C:\Users\mo\notes.txt", 1)));
        assert!(!Kind::Archives.of(&file(r"C:\Users\mo\zip", 1)), "no extension");
    }

    #[test]
    fn finds_by_a_piece_of_the_name_and_by_kind() {
        let find =
            |query: &str, kinds: &[&str]| Find::parse(query, "size", &kinds.iter().map(|k| k.to_string()).collect::<Vec<_>>()).unwrap();
        let video = file(r"C:\Users\mo\Videos\CapCut export.mp4", 1);
        let zip = file(r"C:\Users\mo\Downloads\capcut-logs.zip", 1);
        let dir = folder(r"C:\Users\mo\AppData\Local\CapCut", 1);
        assert!(find("", &[]).keeps(&video, "CapCut export.mp4"));
        assert!(!find("", &[]).narrows());
        // Any case, spaces around ignored.
        let capcut = find("  capCUT ", &[]);
        assert!(capcut.narrows());
        assert!(capcut.keeps(&video, "CapCut export.mp4") && capcut.keeps(&dir, "CapCut"));
        assert!(!capcut.keeps(&file(r"C:\x\other.mp4", 1), "other.mp4"));
        // By the name shown: a named cache is found by its name.
        assert!(find("capcut cache", &[]).keeps(&folder(r"C:\x\Cache", 1), "CapCut cache"));
        // Any of the kinds asked for, and the name too.
        let both = find("", &["videos", "archives"]);
        assert!(both.keeps(&video, "") && both.keeps(&zip, "") && !both.keeps(&dir, ""));
        assert!(!find("export", &["archives"]).keeps(&video, "CapCut export.mp4"));
    }

    #[test]
    fn reads_only_what_it_knows() {
        let kinds = |k: &[&str]| k.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let find = Find::parse("x", "used", &kinds(&["disk_images", "folders", "folders"])).unwrap();
        assert_eq!((find.sort, find.kinds), (Sort::Used, vec![Kind::DiskImages, Kind::Folders]));
        assert!(Find::parse("x", "biggest", &[]).is_err());
        assert!(Find::parse("x", "size", &kinds(&["Videos"])).is_err());
        let long = "a".repeat(5_000);
        assert_eq!(Find::parse(&long, "name", &[]).unwrap().query.len(), LONGEST_QUERY);
        // A new list starts whole, in the same order.
        let mut find = Find::parse("x", "name", &kinds(&["videos"])).unwrap();
        find.reset();
        assert_eq!(find, Find { sort: Sort::Name, ..Find::default() });
    }

    #[test]
    fn sorts_by_size_last_use_or_name() {
        let now = 1_000_000_000_000;
        let day = 86_400_000;
        let mut items = vec![folder(r"C:\b\beta", 30), file(r"C:\a\Alpha.zip", 10), folder(r"C:\c\gamma", 20), file(r"C:\d\delta", 5)];
        let mut usage = HashMap::new();
        usage.insert(PathBuf::from(r"C:\b\beta"), Usage { at: now - 2 * day, kind: UsageKind::Changed });
        usage.insert(PathBuf::from(r"C:\a\Alpha.zip"), Usage { at: now - 400 * day, kind: UsageKind::Opened });
        // Only the folder's own date: says nothing, so it sorts with the unknown.
        usage.insert(PathBuf::from(r"C:\c\gamma"), Usage { at: now - 900 * day, kind: UsageKind::FolderOnly });
        let name = |i: &Item| i.path.file_name().unwrap().to_string_lossy().into_owned();

        sort(&mut items, Sort::Name, &usage, name);
        assert_eq!(names(&items), ["Alpha.zip", "beta", "delta", "gamma"], "whatever the case");
        sort(&mut items, Sort::Used, &usage, name);
        assert_eq!(names(&items)[..2], ["Alpha.zip", "beta"], "longest unused first");
        assert_eq!(names(&items)[2..], ["delta", "gamma"], "then the undated, in the order they were");
        sort(&mut items, Sort::Size, &usage, name);
        assert_eq!(names(&items), ["beta", "gamma", "Alpha.zip", "delta"]);
    }
}
