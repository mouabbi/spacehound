use serde::Serialize;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum CategoryId {
    Apps,
    Developer,
    Photos,
    Videos,
    Documents,
    Music,
    System,
    Caches,
    Trash,
}

/// One value per category, indexed by `CategoryId as usize`.
pub type PerCategory<T> = [T; 9];

impl CategoryId {
    /// Order of the segments in the meter and of the category list.
    pub const ALL: [CategoryId; 9] = [
        CategoryId::Apps,
        CategoryId::Developer,
        CategoryId::Photos,
        CategoryId::Videos,
        CategoryId::Documents,
        CategoryId::Music,
        CategoryId::System,
        CategoryId::Caches,
        CategoryId::Trash,
    ];

    pub fn index(self) -> usize {
        self as usize
    }

    pub fn info(self) -> &'static Category {
        &CATEGORIES[self as usize]
    }

    pub fn name(self) -> &'static str {
        self.info().name
    }

    /// Caches and the Recycle Bin: the only categories cleared as a whole.
    pub fn clearable(self) -> bool {
        CLEARABLE.contains(&self)
    }
}

/// safe:   rebuilds on its own or was already thrown away; clearing loses nothing.
/// review: yours to decide; shown, never deleted for you.
/// keep:   personal data or managed by Windows; never offered for deletion.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Tier {
    Safe,
    Review,
    Keep,
}

impl Tier {
    pub fn label(self) -> &'static str {
        match self {
            Tier::Safe => "Safe to clear",
            Tier::Review => "Review first",
            Tier::Keep => "Keep",
        }
    }
}

pub struct Category {
    pub id: CategoryId,
    pub name: &'static str,
    pub color: (u8, u8, u8),
    pub tier: Tier,
    pub blurb: &'static str,
}

pub static CATEGORIES: [Category; 9] = [
    Category {
        id: CategoryId::Apps,
        name: "Apps",
        color: (59, 130, 246),
        tier: Tier::Review,
        blurb: "Programs and the data they keep: Program Files, AppData, ProgramData.",
    },
    Category {
        id: CategoryId::Developer,
        name: "Developer",
        color: (34, 197, 94),
        tier: Tier::Review,
        blurb: "Toolchains, SDKs, package stores, containers and tool folders.",
    },
    Category {
        id: CategoryId::Photos,
        name: "Photos",
        color: (236, 72, 153),
        tier: Tier::Keep,
        blurb: "Your pictures and screenshots.",
    },
    Category {
        id: CategoryId::Videos,
        name: "Videos",
        color: (139, 92, 246),
        tier: Tier::Keep,
        blurb: "Your videos, game clips and screen recordings.",
    },
    Category {
        id: CategoryId::Documents,
        name: "Documents",
        color: (34, 211, 238),
        tier: Tier::Review,
        blurb: "Documents, Desktop, Downloads, OneDrive and other folders in your home.",
    },
    Category {
        id: CategoryId::Music,
        name: "Music",
        color: (234, 179, 8),
        tier: Tier::Keep,
        blurb: "Your music and audio projects.",
    },
    Category {
        id: CategoryId::System,
        name: "System data",
        color: (156, 163, 175),
        tier: Tier::Keep,
        blurb: "Windows itself, the page file, restore points and anything this scan cannot read. Windows manages these.",
    },
    Category {
        id: CategoryId::Caches,
        name: "Caches",
        color: (249, 115, 22),
        tier: Tier::Safe,
        blurb: "Temporary files and caches. Apps and tools rebuild them when they need them.",
    },
    Category {
        id: CategoryId::Trash,
        name: "Recycle Bin",
        color: (239, 68, 68),
        tier: Tier::Safe,
        blurb: "Things you have already deleted.",
    },
];

/// The categories spacehound is willing to clear, in the order it suggests them.
pub const CLEARABLE: [CategoryId; 2] = [CategoryId::Caches, CategoryId::Trash];
