//! Clearing a whole category: all caches, or the whole Recycle Bin.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use crate::browse::{drop_record, has_odd_name, remove_all, risky, via_link};
use crate::categories::CategoryId;
use crate::layout::Layout;
use crate::paths::{key, name};
use crate::scan::{Item, dir_size};
use crate::sys::{file_bytes, is_link};
use crate::t;

/// Everything directly inside the category's folders: what clearing would
/// remove. Sizes come from the scan where it measured them.
pub fn plan(category: CategoryId, known: &[Item], layout: &Layout) -> Vec<Item> {
    let sizes = known_sizes(known);
    let mut items: Vec<Item> = layout.roots_of(category).flat_map(|root| plan_in(&root.path, category, &sizes, layout)).collect();
    items.sort_by_key(|item| std::cmp::Reverse(item.size));
    items
}

/// What clearing one of the category's folders would remove: everything
/// directly inside it. Folders the scan did not list on their own (inside
/// a cache it listed as one item) are measured here.
pub fn plan_folder(folder: &Path, category: CategoryId, known: &[Item], layout: &Layout) -> Vec<Item> {
    let mut items = plan_in(folder, category, &known_sizes(known), layout);
    items.sort_by_key(|item| std::cmp::Reverse(item.size));
    items
}

fn known_sizes(known: &[Item]) -> HashMap<String, u64> {
    known.iter().map(|i| (key(&i.path), i.size)).collect()
}

fn plan_in(folder: &Path, category: CategoryId, sizes: &HashMap<String, u64>, layout: &Layout) -> Vec<Item> {
    let parent = key(folder);
    let Ok(entries) = fs::read_dir(folder) else { return Vec::new() };
    let mut items = Vec::new();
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
        let size = match sizes.get(&path_key) {
            Some(size) => *size,
            None if md.is_dir() => dir_size(&path, &AtomicBool::new(false)).bytes,
            None => file_bytes(&md),
        };
        items.push(Item { path, size, dir: md.is_dir() });
    }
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

/// Why an item was left alone: a program holds it open.
pub fn in_use() -> &'static str {
    t!("skip.in_use")
}

/// Why an item was left alone: Windows or the account needs it.
pub fn protected() -> &'static str {
    t!("skip.protected")
}

/// Why an item was left alone: Windows would read its name as another.
pub fn odd_name() -> &'static str {
    t!("skip.odd_name")
}

/// Why an item was left alone: removing it would follow a link elsewhere.
pub fn linked() -> &'static str {
    t!("skip.linked")
}

#[derive(Debug)]
pub struct Skipped {
    pub path: PathBuf,
    pub why: &'static str,
}

#[derive(Debug, Default)]
pub struct CleanResult {
    pub freed: u64,
    pub removed: usize,
    /// Things that could not be removed, and why.
    pub skipped: Vec<Skipped>,
}

/// Why an item must be left alone, checked right before it is deleted.
fn refusal(category: CategoryId, item: &Item, layout: &Layout) -> Option<&'static str> {
    if layout.look_only.is_some() || !category.clearable() || !layout.inside_category(category, &item.path) {
        return Some(protected());
    }
    if has_odd_name(&item.path) {
        return Some(odd_name());
    }
    if let Some(why) = risky(&item.path, layout) {
        let kept = layout.kept().refusal(&key(&item.path)) == Some(why);
        return Some(if kept { t!("left.kept") } else { protected() });
    }
    // The list as it is now: clearing takes minutes, and the other app may
    // have kept something since it started.
    if layout.kept().again().refusal(&key(&item.path)).is_some() {
        return Some(t!("left.kept"));
    }
    if via_link(&item.path) {
        return Some(linked());
    }
    None
}

/// Removes each planned item for good, reporting every one as it goes.
/// With `dry_run`, goes through the motions and deletes nothing.
pub fn clean(category: CategoryId, items: &[Item], layout: &Layout, dry_run: bool, mut progress: impl FnMut(&Path, u64)) -> CleanResult {
    let mut result = CleanResult::default();
    for item in items {
        let freed = if let Some(why) = refusal(category, item, layout) {
            result.skipped.push(Skipped { path: item.path.clone(), why });
            0
        } else if dry_run {
            std::thread::sleep(std::time::Duration::from_millis(25 + (item.size / 20_000_000).min(120)));
            item.size
        } else {
            let gone = remove_all(&item.path);
            if category == CategoryId::Trash {
                drop_record(&item.path, layout);
            }
            if gone {
                item.size
            } else {
                // Some of it is in use (a temp file an app holds open): count what went.
                result.skipped.push(Skipped { path: item.path.clone(), why: in_use() });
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::Root;
    use crate::test_util::{junction, layout, temp_folder, verbatim};

    fn item(path: PathBuf) -> Item {
        Item { path, size: 4, dir: false }
    }

    fn run(items: &[Item], layout: &Layout) -> CleanResult {
        clean(CategoryId::Caches, items, layout, false, |_, _| {})
    }

    #[test]
    fn skips_names_ending_in_a_dot_or_space() {
        let base = temp_folder("clean-odd");
        let cache = base.join("cache");
        fs::create_dir_all(&cache).unwrap();
        fs::write(cache.join("backup"), b"keep").unwrap();
        fs::write(verbatim(&cache.join("backup ")), b"odd").unwrap();
        let l = layout(&base, vec![Root::new(cache.clone(), CategoryId::Caches)], vec![]);

        let result = run(&[item(cache.join("backup "))], &l);
        assert_eq!(result.removed, 0);
        assert_eq!(result.skipped[0].why, odd_name());
        assert!(cache.join("backup").exists(), "the look-alike must stay");
        fs::remove_file(verbatim(&cache.join("backup "))).unwrap();
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn skips_items_holding_protected_folders() {
        let base = temp_folder("clean-protected");
        let cache = base.join("cache");
        fs::create_dir_all(cache.join("app").join("profile")).unwrap();
        fs::write(cache.join("app").join("profile").join("login.db"), b"keep").unwrap();
        let l = layout(&base, vec![Root::new(cache.clone(), CategoryId::Caches)], vec![cache.join("app").join("profile")]);

        let result = run(&[Item { path: cache.join("app"), size: 4, dir: true }], &l);
        assert_eq!(result.skipped[0].why, protected());
        assert!(cache.join("app").join("profile").join("login.db").exists());
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn clears_a_cache_inside_a_sealed_folder_but_nothing_else_there() {
        let base = temp_folder("clean-sealed");
        let profile = base.join("profile");
        let cache = profile.join("Cache");
        fs::create_dir_all(&cache).unwrap();
        fs::write(cache.join("f_0001"), b"junk").unwrap();
        fs::write(profile.join("Login Data"), b"keep").unwrap();
        let l = layout(&base, vec![Root::new(cache.clone(), CategoryId::Caches)], vec![]).seal(vec![profile.clone()]);

        let items = plan(CategoryId::Caches, &[], &l);
        assert_eq!(items.len(), 1);
        let result = run(&items, &l);
        assert!(result.skipped.is_empty(), "{:?}", result.skipped);
        assert!(!cache.join("f_0001").exists());
        assert!(profile.join("Login Data").exists());
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn skips_what_a_sealed_folder_inside_a_cache_keeps() {
        let base = temp_folder("clean-sealed-inside");
        let cache = base.join("cache");
        let keys = cache.join("app").join("keys");
        fs::create_dir_all(&keys).unwrap();
        fs::write(keys.join("id_rsa"), b"keep").unwrap();
        let l = layout(&base, vec![Root::new(cache.clone(), CategoryId::Caches)], vec![]).seal(vec![keys.clone()]);

        let result = run(&[item(keys.join("id_rsa"))], &l);
        assert_eq!(result.skipped[0].why, protected());
        assert!(keys.join("id_rsa").exists());
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn every_cache_and_bin_root_on_the_system_drive_stays_clearable() {
        let l = crate::test_util::system_layout();
        let mut checked = 0;
        for category in [CategoryId::Caches, CategoryId::Trash] {
            for root in l.roots_of(category) {
                let inside = item(root.path.join("f_0001"));
                assert_eq!(risky(&inside.path, &l), None, "{}", root.path.display());
                assert_eq!(refusal(category, &inside, &l), None, "{}", root.path.display());
                checked += 1;
            }
        }
        assert!(checked >= 20, "only {checked} roots checked");
    }

    #[test]
    fn skips_links_and_items_reached_through_them() {
        let base = temp_folder("clean-links");
        let outside = base.join("outside");
        let cache = base.join("cache");
        fs::create_dir_all(&outside).unwrap();
        fs::create_dir_all(&cache).unwrap();
        fs::write(outside.join("keep.txt"), b"keep").unwrap();
        fs::write(cache.join("old.tmp"), b"junk").unwrap();
        let linked_root = base.join("linked-cache");
        if !junction(&cache.join("link"), &outside) || !junction(&linked_root, &outside) {
            eprintln!("skipped: could not make a junction");
            let _ = fs::remove_dir(cache.join("link"));
            fs::remove_dir_all(&base).unwrap();
            return;
        }

        // A junction inside a cache folder.
        let l = layout(&base, vec![Root::new(cache.clone(), CategoryId::Caches)], vec![]);
        let result = run(&[item(cache.join("link")), item(cache.join("old.tmp"))], &l);
        assert_eq!(result.removed, 1);
        assert_eq!(result.skipped.len(), 1);
        assert_eq!(result.skipped[0].why, linked());
        assert!(!cache.join("old.tmp").exists());

        // A cache folder that became a junction after the scan.
        let l = layout(&base, vec![Root::new(linked_root.clone(), CategoryId::Caches)], vec![]);
        let result = run(&[item(linked_root.join("keep.txt"))], &l);
        assert_eq!(result.skipped[0].why, linked());
        assert!(outside.join("keep.txt").exists());

        fs::remove_dir(cache.join("link")).unwrap();
        fs::remove_dir(&linked_root).unwrap();
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn clears_the_bin_with_its_records() {
        let base = temp_folder("clean-bin");
        let bin = base.join("bin");
        fs::create_dir_all(bin.join("$RAB")).unwrap();
        fs::write(bin.join("$RAB").join("a.txt"), b"data").unwrap();
        fs::write(bin.join("$IAB"), b"record").unwrap();
        let l = layout(&base, vec![Root::new(bin.clone(), CategoryId::Trash)], vec![]);

        let items = plan(CategoryId::Trash, &[], &l);
        assert_eq!(items.len(), 1, "only $R items are planned");
        let result = clean(CategoryId::Trash, &items, &l, false, |_, _| {});
        assert!(result.skipped.is_empty());
        assert!(!bin.join("$RAB").exists());
        assert!(!bin.join("$IAB").exists());
        fs::remove_dir_all(&base).unwrap();
    }
}
