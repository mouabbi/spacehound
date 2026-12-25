//! The parts of spacehound that know nothing about the screen: measuring a
//! drive, sorting what is on it into categories, labelling items as junk or
//! unused, finding where the space in a folder really is, removing things
//! safely, and opening what Windows offers (uninstallers, Settings). The
//! terminal app and the desktop app both build on this.

pub mod appcaches;
pub mod apps;
pub mod browse;
pub mod categories;
pub mod classify;
pub mod clean;
pub mod demo;
pub mod developer;
pub mod drives;
pub mod format;
pub mod growth;
pub mod history;
pub mod i18n;
pub mod kept;
pub mod launches;
pub mod layout;
pub mod paths;
pub mod recycle;
pub mod saved;
pub mod scan;
pub mod shell;
pub mod sys;
pub mod system_data;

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

    /// The real system-drive layout for a made-up account at C:\Users\mo,
    /// with a Recycle Bin, before checking which folders exist.
    pub fn system_layout() -> Layout {
        use crate::categories::CategoryId::Trash;
        use crate::layout::{Env, parts_for};
        let home = PathBuf::from("C:\\Users\\mo");
        let env = Env {
            folders: crate::layout::UserFolders::under(&home),
            local: home.join("AppData\\Local"),
            roaming: home.join("AppData\\Roaming"),
            home,
            program_files: PathBuf::from("C:\\Program Files"),
            program_files_x86: PathBuf::from("C:\\Program Files (x86)"),
            program_data: PathBuf::from("C:\\ProgramData"),
        };
        let drive = Drive::new('C', "Windows", "NTFS", DriveKind::System);
        let (mut parts, sealed) = parts_for(&drive, &env);
        parts.roots.push(Root::new(PathBuf::from("C:\\$Recycle.Bin\\S-1-5-21-1"), Trash));
        Layout::new(parts).seal(sealed)
    }

    /// Sets when a file or folder was last modified to `days` days ago, and
    /// returns that time in milliseconds since 1970. Makes the file when missing.
    pub fn set_age(path: &Path, days: u64) -> i64 {
        let when = std::time::SystemTime::now() - std::time::Duration::from_secs(days * 86_400);
        let mut options = std::fs::OpenOptions::new();
        options.write(true);
        if path.is_dir() {
            #[cfg(windows)]
            {
                use std::os::windows::fs::OpenOptionsExt;
                // FILE_FLAG_BACKUP_SEMANTICS: needed to open a folder.
                options.custom_flags(0x0200_0000);
            }
        } else {
            options.create(true).truncate(false);
        }
        options.open(path).unwrap().set_modified(when).unwrap();
        when.duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as i64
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
