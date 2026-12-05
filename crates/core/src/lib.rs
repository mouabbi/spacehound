//! The parts of spacehound that know nothing about the screen: measuring a
//! drive, sorting what is on it into categories, labelling items as junk or
//! unused, finding where the space in a folder really is, and removing things
//! safely. The terminal app and a future desktop app both build on this.

pub mod browse;
pub mod categories;
pub mod classify;
pub mod clean;
pub mod demo;
pub mod drives;
pub mod format;
pub mod layout;
pub mod paths;
pub mod recycle;
pub mod scan;
pub mod sys;

pub use categories::{CategoryId, Tier};
pub use scan::Item;

#[cfg(test)]
mod test_util {
    use std::path::{Path, PathBuf};

    use crate::drives::{Drive, DriveKind};
    use crate::layout::{Layout, LayoutParts, Root};

    /// A fresh, empty folder in the temp folder for one test.
    pub fn temp_folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("spacehound-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A layout made of the given roots, with home inside `base`.
    pub fn layout(base: &Path, roots: Vec<Root>, protected: Vec<PathBuf>) -> Layout {
        let drive = Drive::new('C', "Windows", "NTFS", DriveKind::Data);
        let home = base.join("home");
        Layout::new(LayoutParts { drive, home, roots, look_only: None, skip: vec![], protected, managed: vec![] })
    }

    /// The same path with the `\\?\` prefix, so Windows keeps trailing dots and spaces.
    pub fn verbatim(path: &Path) -> PathBuf {
        PathBuf::from(format!("\\\\?\\{}", path.display()))
    }

    /// Makes a directory junction at `link` pointing to `target`. False when
    /// this system cannot make one, so the test can be skipped.
    pub fn junction(link: &Path, target: &Path) -> bool {
        std::process::Command::new("cmd")
            .arg("/c")
            .arg("mklink")
            .arg("/J")
            .arg(link)
            .arg(target)
            .output()
            .is_ok_and(|out| out.status.success())
            && crate::sys::is_link_path(link)
    }
}
