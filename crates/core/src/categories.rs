use serde::{Deserialize, Serialize};

use crate::t;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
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

    /// "Apps", "System data", in the current language.
    pub fn name(self) -> &'static str {
        self.info().name()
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
            Tier::Safe => t!("tier.safe"),
            Tier::Review => t!("tier.review"),
            Tier::Keep => t!("tier.keep"),
        }
    }
}

pub struct Category {
    pub id: CategoryId,
    pub color: (u8, u8, u8),
    pub tier: Tier,
}

impl Category {
    /// "Apps", "System data", in the current language.
    pub fn name(&self) -> &'static str {
        match self.id {
            CategoryId::Apps => t!("cat.apps"),
            CategoryId::Developer => t!("cat.developer"),
            CategoryId::Photos => t!("cat.photos"),
            CategoryId::Videos => t!("cat.videos"),
            CategoryId::Documents => t!("cat.documents"),
            CategoryId::Music => t!("cat.music"),
            CategoryId::System => t!("cat.system"),
            CategoryId::Caches => t!("cat.caches"),
            CategoryId::Trash => t!("cat.trash"),
        }
    }

    /// One sentence on what the category holds.
    pub fn blurb(&self) -> &'static str {
        match self.id {
            CategoryId::Apps => t!("cat.apps.blurb"),
            CategoryId::Developer => t!("cat.developer.blurb"),
            CategoryId::Photos => t!("cat.photos.blurb"),
            CategoryId::Videos => t!("cat.videos.blurb"),
            CategoryId::Documents => t!("cat.documents.blurb"),
            CategoryId::Music => t!("cat.music.blurb"),
            CategoryId::System => t!("cat.system.blurb"),
            CategoryId::Caches => t!("cat.caches.blurb"),
            CategoryId::Trash => t!("cat.trash.blurb"),
        }
    }
}

pub static CATEGORIES: [Category; 9] = [
    Category { id: CategoryId::Apps, color: (59, 130, 246), tier: Tier::Review },
    Category { id: CategoryId::Developer, color: (34, 197, 94), tier: Tier::Review },
    Category { id: CategoryId::Photos, color: (236, 72, 153), tier: Tier::Keep },
    Category { id: CategoryId::Videos, color: (139, 92, 246), tier: Tier::Keep },
    Category { id: CategoryId::Documents, color: (34, 211, 238), tier: Tier::Review },
    Category { id: CategoryId::Music, color: (234, 179, 8), tier: Tier::Keep },
    Category { id: CategoryId::System, color: (156, 163, 175), tier: Tier::Keep },
    Category { id: CategoryId::Caches, color: (249, 115, 22), tier: Tier::Safe },
    Category { id: CategoryId::Trash, color: (239, 68, 68), tier: Tier::Safe },
];

/// The categories spacehound is willing to clear, in the order it suggests them.
pub const CLEARABLE: [CategoryId; 2] = [CategoryId::Caches, CategoryId::Trash];
