//! What can be picked: the order and kind of the list, the Windows tools and uninstallers offered.

use spacehound_core::apps;
use spacehound_core::paths::name;
use spacehound_core::scan::Item;
use spacehound_core::system_data::SystemPart;
use spacehound_core::t;

/// How an installed app is uninstalled.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Uninstall {
    /// With its own uninstaller. Most ask before they remove anything;
    /// Squirrel's (Discord, Slack) removes the app at once.
    Own { name: String, command: String },
    /// From Settings › Apps, when its uninstaller is not known.
    Settings { name: String },
}

impl Uninstall {
    /// What the second press does: "uninstall CapCut", "uninstall Discord
    /// right away" (its uninstaller asks nothing more), "open Settings › Apps".
    pub fn words(&self) -> String {
        match self {
            Uninstall::Own { name, command } if apps::removes_at_once(command) => t!("uninstall.right_away", name = name),
            Uninstall::Own { name, .. } => t!("uninstall.own", name = name),
            Uninstall::Settings { .. } => t!("uninstall.open_settings").into(),
        }
    }
}

/// The Windows tools that shrink a part of System data, as the desktop app's
/// System data cards offer them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    StorageSense,
    DiskCleanup,
}

impl Tool {
    pub fn name(self) -> &'static str {
        match self {
            Tool::StorageSense => t!("tool.storage_sense"),
            Tool::DiskCleanup => t!("tool.disk_cleanup"),
        }
    }

    /// The key that opens it, and what the key says: "s open storage sense".
    pub fn key(self) -> (&'static str, &'static str) {
        match self {
            Tool::StorageSense => ("s", t!("key.storage_sense")),
            Tool::DiskCleanup => ("n", t!("key.disk_cleanup")),
        }
    }

    /// The tools a part's way to shrink names: "Storage Sense or Disk Cleanup › …".
    pub fn for_part(part: &SystemPart) -> Vec<Tool> {
        let shrink = part.shrink.unwrap_or_default();
        [Tool::StorageSense, Tool::DiskCleanup].into_iter().filter(|t| shrink.contains(t.name())).collect()
    }
}

/// The order of the list: s goes from one to the next.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Sort {
    /// Biggest first, the order the scan and the folder listings give.
    #[default]
    Size,
    /// Untouched longest first, so what is probably unused comes up; items
    /// without a telling date go last, biggest first.
    LastUsed,
    /// A to Z by the name shown.
    Name,
}

impl Sort {
    pub fn next(self) -> Sort {
        match self {
            Sort::Size => Sort::LastUsed,
            Sort::LastUsed => Sort::Name,
            Sort::Name => Sort::Size,
        }
    }

    /// What the list header says: "by size".
    pub fn words(self) -> &'static str {
        match self {
            Sort::Size => t!("sort.size"),
            Sort::LastUsed => t!("sort.last_used"),
            Sort::Name => t!("sort.name"),
        }
    }
}

/// Which items the list shows, by what they are: t goes from one to the next.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum ItemType {
    #[default]
    All,
    Videos,
    Archives,
    Installers,
    DiskImages,
    Folders,
}

const VIDEOS: &[&str] = &["mp4", "mkv", "mov", "avi", "wmv", "webm", "m4v", "flv", "mpg", "mpeg", "3gp", "mts", "m2ts", "vob"];
const ARCHIVES: &[&str] = &["zip", "rar", "7z", "tar", "gz", "tgz", "bz2", "xz", "zst", "cab"];
const INSTALLERS: &[&str] = &["msi", "msix", "msixbundle", "appx", "appxbundle", "msu"];
const DISK_IMAGES: &[&str] = &["iso", "img", "vhd", "vhdx", "vmdk", "qcow2", "vdi", "wim", "esd", "dmg"];

impl ItemType {
    pub fn next(self) -> ItemType {
        match self {
            ItemType::All => ItemType::Videos,
            ItemType::Videos => ItemType::Archives,
            ItemType::Archives => ItemType::Installers,
            ItemType::Installers => ItemType::DiskImages,
            ItemType::DiskImages => ItemType::Folders,
            ItemType::Folders => ItemType::All,
        }
    }

    /// What the list header says: "videos".
    pub fn words(self) -> &'static str {
        match self {
            ItemType::All => t!("type.all"),
            ItemType::Videos => t!("type.videos"),
            ItemType::Archives => t!("type.archives"),
            ItemType::Installers => t!("type.installers"),
            ItemType::DiskImages => t!("type.disk_images"),
            ItemType::Folders => t!("type.folders"),
        }
    }

    /// True when the item is of this type. Files go by their extension; an
    /// installer is also a program whose name says setup or install.
    pub fn matches(self, item: &Item) -> bool {
        let lower = name(&item.path).to_lowercase();
        let ext = lower.rsplit_once('.').map_or("", |(_, ext)| ext);
        let file_of = |list: &[&str]| !item.dir && list.contains(&ext);
        match self {
            ItemType::All => true,
            ItemType::Folders => item.dir,
            ItemType::Videos => file_of(VIDEOS),
            ItemType::Archives => file_of(ARCHIVES),
            ItemType::Installers => file_of(INSTALLERS) || (file_of(&["exe"]) && (lower.contains("setup") || lower.contains("install"))),
            ItemType::DiskImages => file_of(DISK_IMAGES),
        }
    }
}
