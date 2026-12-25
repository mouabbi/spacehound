//! The folders and files the person asked spacehound to always keep. One list
//! for both apps, in %LOCALAPPDATA%\spacehound\keep.json. It can only make
//! spacehound refuse more: what is on it, inside it, or holds it is never
//! removed.
//!
//! A list that is there but cannot be read refuses every removal, and is never
//! written over: losing it quietly would lose the protection the person asked
//! for. Things are kept by path, so a folder that is moved, or a drive that
//! comes back under another letter, is no longer covered.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::classify::{Label, Verdict};
use crate::paths::{at_or_inside, inside, is_odd_form, key};
use crate::t;

/// The version of the file. One written by a newer version is not guessed at:
/// it counts as unreadable.
const FORMAT: u32 = 1;

#[derive(Serialize, Deserialize)]
struct Saved {
    format: u32,
    paths: Vec<PathBuf>,
}

/// The list as it was last read. The default is empty and kept nowhere: the
/// demo's, and the tests'.
#[derive(Clone, Debug, Default)]
pub struct Kept {
    /// Where the list is kept, or None when it lasts until the app closes.
    file: Option<PathBuf>,
    paths: Vec<PathBuf>,
    keys: Vec<String>,
    unreadable: bool,
}

impl Kept {
    /// Where the list is kept, or None when Windows names no AppData\Local.
    pub fn file() -> Option<PathBuf> {
        let local = std::env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty())?;
        Some(PathBuf::from(local).join("spacehound").join("keep.json"))
    }

    /// This account's list.
    pub fn load() -> Kept {
        Kept::file().map(|file| Kept::load_from(&file)).unwrap_or_default()
    }

    /// The list in a file: empty when there is no such file, unreadable when
    /// there is one that does not hold a list this version understands.
    pub fn load_from(file: &Path) -> Kept {
        let mut kept = Kept { file: Some(file.to_path_buf()), ..Kept::default() };
        match read(file) {
            Some(paths) => kept.set(paths),
            None => kept.unreadable = true,
        }
        kept
    }

    fn set(&mut self, paths: Vec<PathBuf>) {
        self.keys = paths.iter().map(|path| key(path)).collect();
        self.paths = paths;
    }

    /// What is on the list, in the order it was added.
    pub fn paths(&self) -> &[PathBuf] {
        &self.paths
    }

    /// True when the list is there but cannot be read: nothing may be removed.
    pub fn unreadable(&self) -> bool {
        self.unreadable
    }

    /// True when this very path is on the list.
    pub fn lists(&self, path: &Path) -> bool {
        self.keys.contains(&key(path))
    }

    /// True when the path is on the list or inside something on it.
    pub fn keeps(&self, path_key: &str) -> bool {
        self.keys.iter().any(|kept| at_or_inside(path_key, kept))
    }

    /// True when something on the list lies inside this folder.
    pub fn holds(&self, path_key: &str) -> bool {
        self.keys.iter().any(|kept| inside(kept, path_key))
    }

    /// True when removing this path would remove something on the list.
    pub fn touches(&self, path: &Path) -> bool {
        let path_key = key(path);
        self.keeps(&path_key) || self.holds(&path_key)
    }

    /// Why this path stays, or None. Goes by the list as it was last read.
    pub fn refusal(&self, path_key: &str) -> Option<&'static str> {
        if self.unreadable {
            Some(t!("refuse.kept_unreadable"))
        } else if self.keeps(path_key) {
            Some(t!("refuse.kept"))
        } else if self.holds(path_key) {
            Some(t!("refuse.holds_kept"))
        } else {
            None
        }
    }

    /// The list with what the file holds now added to it: the other app may
    /// have kept something since. Only ever adds; what the other app took off
    /// goes at the next scan.
    pub fn again(&self) -> Kept {
        let Some(file) = &self.file else { return self.clone() };
        let now = Kept::load_from(file);
        let mut both = self.clone();
        both.unreadable |= now.unreadable;
        for (path, path_key) in now.paths.into_iter().zip(now.keys) {
            if !both.keys.contains(&path_key) {
                both.paths.push(path);
                both.keys.push(path_key);
            }
        }
        both
    }

    /// Puts a path on the list and saves it.
    pub fn add(&mut self, path: &Path) -> Result<(), String> {
        if !usable(path) || path.to_str().is_none() {
            return Err(t!("refuse.cannot_keep").into());
        }
        self.change(|paths| {
            if !paths.iter().any(|kept| key(kept) == key(path)) {
                paths.push(path.to_path_buf());
            }
        })
    }

    /// Takes a path off the list and saves it.
    pub fn take_off(&mut self, path: &Path) -> Result<(), String> {
        self.change(|paths| paths.retain(|kept| key(kept) != key(path)))
    }

    /// Changes the list as the file holds it now, not as it was read when the
    /// app started. Nothing changes when it cannot be read or saved.
    fn change(&mut self, change: impl FnOnce(&mut Vec<PathBuf>)) -> Result<(), String> {
        let mut paths = match &self.file {
            None => self.paths.clone(),
            Some(file) => match read(file) {
                Some(paths) => paths,
                None => {
                    self.unreadable = true;
                    return Err(t!("refuse.kept_unreadable").into());
                }
            },
        };
        change(&mut paths);
        if let Some(file) = &self.file {
            write(file, &paths).map_err(|why| t!("refuse.kept_not_saved", why = why))?;
        }
        self.unreadable = false;
        self.set(paths);
        Ok(())
    }
}

/// The label of something kept: never junk or unused, so it is not counted as
/// space to win. What Windows or a tool manages keeps its own label.
pub fn label_kept(label: Label, path: &Path, kept: &Kept) -> Label {
    if label.verdict == Verdict::System {
        return label;
    }
    let path_key = key(path);
    let reason = if kept.keeps(&path_key) {
        t!("reason.kept")
    } else if kept.holds(&path_key) {
        t!("reason.holds_kept")
    } else {
        return label;
    };
    Label { verdict: Verdict::Yours, reason: reason.into() }
}

/// True for a full path that can be matched against what is on a drive. One
/// that cannot would protect nothing while looking as if it did.
fn usable(path: &Path) -> bool {
    let text = path.to_string_lossy().replace('/', "\\");
    let on_drive = text.as_bytes().first().is_some_and(u8::is_ascii_alphabetic) && text.get(1..3) == Some(":\\");
    (on_drive || text.starts_with(r"\\")) && !is_odd_form(path)
}

/// The paths a file holds: none when there is no file, None when it cannot be
/// read. Tried again a moment later, as the other app may be replacing it.
fn read(file: &Path) -> Option<Vec<PathBuf>> {
    for wait in [20, 80, 0] {
        match std::fs::read(file) {
            Ok(bytes) => return parse(&bytes),
            Err(error) if error.kind() == ErrorKind::NotFound => return Some(Vec::new()),
            Err(_) => std::thread::sleep(Duration::from_millis(wait)),
        }
    }
    None
}

fn parse(bytes: &[u8]) -> Option<Vec<PathBuf>> {
    // Notepad may put a mark at the start of a file edited by hand.
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    let saved = serde_json::from_slice::<Saved>(bytes).ok()?;
    (saved.format == FORMAT && saved.paths.iter().all(|path| usable(path))).then_some(saved.paths)
}

/// Written beside the file, then moved over it, so a crash never leaves half a list.
fn write(file: &Path, paths: &[PathBuf]) -> Result<(), String> {
    let text = serde_json::to_vec_pretty(&Saved { format: FORMAT, paths: paths.to_vec() }).map_err(|e| e.to_string())?;
    if let Some(folder) = file.parent() {
        std::fs::create_dir_all(folder).map_err(|e| e.to_string())?;
    }
    let partial = file.with_extension("json.tmp");
    let written = std::fs::write(&partial, text).and_then(|()| std::fs::rename(&partial, file));
    if written.is_err() {
        let _ = std::fs::remove_file(&partial);
    }
    written.map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::browse::{cannot_remove, delete_for_good, move_to_recycle_bin, risky};
    use crate::categories::CategoryId::{Caches, Documents};
    use crate::clean::{clean, plan};
    use crate::layout::{Layout, Root};
    use crate::test_util::{layout, temp_folder, verbatim};

    fn put(path: &Path) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, [1u8; 64]).unwrap();
    }

    /// Documents with a project, a cache folder, and a cache listed as one item.
    fn pc(name: &str) -> (PathBuf, Layout) {
        let base = temp_folder(name);
        put(&base.join("docs/work/thesis/draft.txt"));
        put(&base.join("docs/old/a.txt"));
        put(&base.join("cache/app/deep/models/big.bin"));
        put(&base.join("cache/other/x.bin"));
        put(&base.join("tool/Cache/one.bin"));
        let roots = vec![
            Root::new(base.join("docs"), Documents),
            Root::new(base.join("cache"), Caches),
            Root::named(base.join("tool/Cache"), Caches, "Tool cache"),
        ];
        let layout = layout(&base, roots, vec![]);
        (base, layout)
    }

    fn keeping(layout: &Layout, path: &Path) -> Layout {
        let mut kept = Kept::default();
        kept.add(path).unwrap();
        layout.clone().with_kept(kept)
    }

    #[test]
    fn what_is_kept_is_refused_with_what_it_is_in_and_what_it_holds() {
        let (base, plain) = pc("kept-refused");
        let thesis = base.join("docs/work/thesis");
        let l = keeping(&plain, &thesis);
        for path in [thesis.clone(), thesis.join("draft.txt"), base.join("docs/work")] {
            assert_eq!(cannot_remove(&path, &plain), None, "{}", path.display());
            assert!(cannot_remove(&path, &l).is_some(), "{}", path.display());
            assert!(risky(&path, &l).is_some(), "{}", path.display());
            assert!(move_to_recycle_bin(&path, &l).is_err(), "{}", path.display());
            assert!(path.exists());
        }
        // Another spelling of the same place.
        let upper = PathBuf::from(thesis.to_string_lossy().to_uppercase());
        assert_eq!(risky(&upper, &l), Some(t!("refuse.kept")));
        assert_eq!(risky(&verbatim(&thesis), &l), Some(t!("refuse.kept")));
        assert_eq!(risky(&base.join("docs/work"), &l), Some(t!("refuse.holds_kept")));
        // A name that only starts the same, and what is beside it, may still go.
        put(&base.join("docs/work/thesis2/a.txt"));
        assert_eq!(cannot_remove(&base.join("docs/work/thesis2"), &l), None);
        assert_eq!(cannot_remove(&base.join("docs/old"), &l), None);
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn clearing_caches_leaves_what_is_kept_deep_inside() {
        let (base, plain) = pc("kept-clear");
        let models = base.join("cache/app/deep/models");
        let l = keeping(&plain, &models);
        let result = clean(Caches, &plan(Caches, &[], &l), &l, false, |_, _| {});
        assert!(models.join("big.bin").exists(), "kept two folders down");
        assert!(!base.join("cache/other").exists(), "the rest is cleared");
        assert!(!base.join("tool/Cache/one.bin").exists());
        assert!(result.skipped.iter().any(|s| s.why == t!("left.kept")), "says why it stays");
        // Deleting the folder around it for good is refused too.
        assert!(delete_for_good(&base.join("cache/app"), Caches, &l).is_err());
        assert!(models.join("big.bin").exists());
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn a_kept_cache_listed_as_one_item_is_not_emptied() {
        let (base, plain) = pc("kept-named");
        let cache = base.join("tool/Cache");
        let l = keeping(&plain, &cache);
        assert_eq!(delete_for_good(&cache, Caches, &l), Err(t!("refuse.kept").into()));
        clean(Caches, &plan(Caches, &[], &l), &l, false, |_, _| {});
        assert!(cache.join("one.bin").exists());
        // Nor when only one thing in it is kept: that one stays.
        put(&cache.join("two.bin"));
        let l = keeping(&plain, &cache.join("two.bin"));
        assert!(delete_for_good(&cache, Caches, &l).is_err());
        clean(Caches, &plan(Caches, &[], &l), &l, false, |_, _| {});
        assert!(cache.join("two.bin").exists() && !cache.join("one.bin").exists());
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn a_list_that_cannot_be_read_refuses_everything_and_is_not_written_over() {
        let (base, plain) = pc("kept-corrupt");
        let file = base.join("keep.json");
        let bad: [&str; 6] = [
            "",
            "{ half",
            r#"{"format":2,"paths":[]}"#,
            r#"{"format":1}"#,
            r#"{"format":1,"paths":["thesis"]}"#,
            r#"{"format":1,"paths":["C:\\Users\\mo\\..\\x"]}"#,
        ];
        for text in bad {
            fs::write(&file, text).unwrap();
            let mut kept = Kept::load_from(&file);
            assert!(kept.unreadable(), "{text}");
            let l = plain.clone().with_kept(kept.clone());
            assert!(move_to_recycle_bin(&base.join("docs/old"), &l).is_err());
            assert!(delete_for_good(&base.join("cache/other"), Caches, &l).is_err());
            assert_eq!(clean(Caches, &plan(Caches, &[], &l), &l, false, |_, _| {}).removed, 0);
            assert!(kept.add(&base.join("docs")).is_err());
            assert!(kept.take_off(&base.join("docs")).is_err());
            assert_eq!(fs::read_to_string(&file).unwrap(), text, "left as it was");
        }
        // A folder where the file should be cannot be read either.
        fs::remove_file(&file).unwrap();
        fs::create_dir(&file).unwrap();
        assert!(Kept::load_from(&file).unreadable());
        assert!(base.join("docs/old/a.txt").exists() && base.join("cache/other/x.bin").exists());
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn what_the_other_app_kept_since_counts_at_once() {
        let (base, plain) = pc("kept-other-app");
        let file = base.join("spacehound").join("keep.json");
        let l = plain.with_kept(Kept::load_from(&file));
        assert_eq!(cannot_remove(&base.join("cache/other"), &l), None, "no file: nothing is kept");
        // The other app keeps two folders; this one still has its old list.
        let mut other = Kept::load_from(&file);
        other.add(&base.join("cache/other")).unwrap();
        other.add(&base.join("docs/old")).unwrap();
        assert!(delete_for_good(&base.join("cache/other"), Caches, &l).is_err());
        assert!(move_to_recycle_bin(&base.join("docs/old"), &l).is_err());
        clean(Caches, &plan(Caches, &[], &l), &l, false, |_, _| {});
        assert!(base.join("cache/other/x.bin").exists() && base.join("docs/old/a.txt").exists());
        // Even while this one is clearing: read again before each item.
        put(&base.join("cache/third/y.bin"));
        let items = plan(Caches, &[], &l);
        let mut left = Vec::new();
        clean(Caches, &items, &l, false, |path, _| {
            if left.is_empty() {
                left = items.iter().map(|i| i.path.clone()).filter(|p| p != path && p.exists()).collect();
                left.iter().for_each(|p| other.add(p).unwrap());
            }
        });
        assert!(!left.is_empty() && left.iter().all(|p| p.exists()), "{left:?}");
        // The other app takes one off: this one goes on keeping it until it reads the list afresh.
        let mine = Kept::load_from(&file);
        other.take_off(&base.join("docs/old")).unwrap();
        assert!(mine.again().lists(&base.join("docs/old")));
        assert!(!Kept::load_from(&file).lists(&base.join("docs/old")));
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn a_change_keeps_what_the_other_app_added() {
        let base = temp_folder("kept-merge");
        let file = base.join("keep.json");
        let (mut a, mut b) = (Kept::load_from(&file), Kept::load_from(&file));
        a.add(Path::new(r"C:\Users\mo\one")).unwrap();
        b.add(Path::new(r"C:\Users\mo\two")).unwrap();
        b.add(Path::new(r"c:\users\MO\two\")).unwrap();
        assert_eq!(Kept::load_from(&file).paths(), [PathBuf::from(r"C:\Users\mo\one"), PathBuf::from(r"C:\Users\mo\two")]);
        a.take_off(Path::new(r"C:\USERS\mo\one")).unwrap();
        assert_eq!(a.paths(), [PathBuf::from(r"C:\Users\mo\two")]);
        assert!(!file.with_extension("json.tmp").exists());
        // A path that would protect nothing is not taken.
        for odd in ["thesis", r"C:thesis", r"C:\a\..\b", ""] {
            assert!(a.add(Path::new(odd)).is_err(), "{odd}");
        }
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn a_kept_item_is_never_labelled_junk() {
        let mut kept = Kept::default();
        kept.add(Path::new(r"C:\code\app\node_modules")).unwrap();
        let junk = || Label { verdict: Verdict::Junk, reason: "x".into() };
        let label = label_kept(junk(), Path::new(r"C:\code\app\node_modules"), &kept);
        assert_eq!((label.verdict, label.tag()), (Verdict::Yours, t!("tag.kept")));
        let label = label_kept(junk(), Path::new(r"C:\code\app"), &kept);
        assert_eq!((label.verdict, label.tag()), (Verdict::Yours, ""));
        assert_eq!(label_kept(junk(), Path::new(r"C:\code\b"), &kept), junk());
        let system = Label { verdict: Verdict::System, reason: "x".into() };
        assert_eq!(label_kept(system.clone(), Path::new(r"C:\code\app\node_modules"), &kept), system);
    }
}
