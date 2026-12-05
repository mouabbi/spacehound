//! Clearing a whole category: all caches, or the whole Recycle Bin.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use crate::browse::remove_all;
use crate::categories::CategoryId;
use crate::layout::Layout;
use crate::paths::{key, name};
use crate::recycle;
use crate::scan::{Item, dir_size};
use crate::sys::{file_bytes, is_link};

/// Everything directly inside the category's folders: what clearing would
/// remove. Sizes come from the scan where it measured them.
pub fn plan(category: CategoryId, known: &[Item], layout: &Layout) -> Vec<Item> {
    let sizes: HashMap<String, u64> = known.iter().map(|i| (key(&i.path), i.size)).collect();
    let mut items = Vec::new();
    for root in layout.roots_of(category) {
        let parent = key(&root.path);
        let Ok(entries) = fs::read_dir(&root.path) else { continue };
        for entry in entries.flatten() {
            let path = entry.path();
            let path_key = key(&path);
            if layout.is_root(&path_key) || layout.skip(&path_key) {
                continue;
            }
            if layout.place(&parent, &name(&path), category, None) != Some(category) {
                continue;
            }
            let Ok(md) = entry.metadata() else { continue };
            if is_link(&md) {
                continue;
            }
            let size = sizes.get(&path_key).copied().unwrap_or_else(|| if md.is_dir() { 0 } else { file_bytes(&md) });
            items.push(Item { path, size, dir: md.is_dir() });
        }
    }
    items.sort_by(|a, b| b.size.cmp(&a.size));
    items
}

/// Bytes still on disk at a path after a removal that did not finish.
fn remaining(path: &Path) -> u64 {
    match fs::symlink_metadata(path) {
        Ok(md) if md.is_dir() => dir_size(path, &AtomicBool::new(false)).bytes,
        Ok(md) => file_bytes(&md),
        Err(_) => 0,
    }
}

#[derive(Debug, Default)]
pub struct CleanResult {
    pub freed: u64,
    pub removed: usize,
    /// Things that could not be removed: in use, or protected.
    pub skipped: Vec<PathBuf>,
}

/// Removes each planned item for good, reporting every one as it goes.
/// With `dry_run`, goes through the motions and deletes nothing.
pub fn clean(category: CategoryId, items: &[Item], layout: &Layout, dry_run: bool, mut progress: impl FnMut(&Path, u64)) -> CleanResult {
    let mut result = CleanResult::default();
    for item in items {
        let allowed = layout.look_only.is_none() && category.clearable() && layout.inside_category(category, &item.path);
        let freed = if !allowed {
            result.skipped.push(item.path.clone());
            0
        } else if dry_run {
            std::thread::sleep(std::time::Duration::from_millis(25 + (item.size / 20_000_000).min(120)));
            item.size
        } else {
            let gone = remove_all(&item.path);
            if category == CategoryId::Trash {
                if let Some(info) = recycle::info_path(&item.path) {
                    let _ = fs::remove_file(info);
                }
            }
            if gone {
                item.size
            } else {
                // Some of it is in use (a temp file an app holds open): count what went.
                result.skipped.push(item.path.clone());
                item.size.saturating_sub(remaining(&item.path))
            }
        };
        if freed > 0 {
            result.freed += freed;
            result.removed += 1;
        }
        progress(&item.path, freed);
    }
    result
}
