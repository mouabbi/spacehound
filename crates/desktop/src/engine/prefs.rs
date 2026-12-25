//! The settings kept between runs: dry run, theme, language, the tour.

use std::path::PathBuf;

use spacehound_core::categories::CategoryId;
use spacehound_core::i18n::{self, Lang};
use spacehound_core::kept::Kept;
use spacehound_core::paths::name;
use spacehound_core::scan::Item;
use spacehound_core::t;

use super::{Engine, NOT_LISTED};
use crate::settings::{self, Settings, Theme};

impl Engine {
    /// Turns pretending on or off. Not while something is being removed, and
    /// never off when spacehound was started with `--dry-run`.
    pub fn set_dry_run(&mut self, on: bool) -> Result<(), String> {
        if self.busy() {
            return self.refuse(t!("refuse.wait_removal"));
        }
        if !on && self.dry_run_forced {
            return self.refuse(t!("refuse.dry_run_forced"));
        }
        self.dry_run = on;
        self.pending = None;
        self.say(if on { t!("note.dry_on") } else { t!("note.dry_off") });
        Ok(())
    }

    // ---- what to always keep ---------------------------------------------------------

    /// Whether a listed item is on the list of what to always keep, or None
    /// when it cannot go on it: only what could be removed can, and nothing in
    /// the Recycle Bin, where Windows may use the same name again.
    pub(super) fn keep_state(&self, item: &Item, removable: bool) -> Option<bool> {
        if self.layout.as_ref().is_some_and(|l| l.kept().lists(&item.path)) {
            return Some(true);
        }
        (removable && self.removal_category(&item.path, self.shown_in(&item.path)) != CategoryId::Trash).then_some(false)
    }

    /// Puts an item on screen on the list of what to always keep.
    pub fn keep(&mut self, path: &str) -> Result<(), String> {
        if self.busy() {
            return self.refuse(t!("refuse.wait_removal"));
        }
        let item = self.listed(path)?;
        if let Some(why) = self.blocked(&item) {
            return self.refuse(why);
        }
        if self.keep_state(&item, true) != Some(false) {
            return self.refuse(t!("refuse.cannot_keep"));
        }
        let name = self.display_name(&item.path);
        self.change_kept(|kept| kept.add(&item.path))?;
        self.say(t!("note.kept", name = name));
        Ok(())
    }

    /// Takes something off that list, by its path as the window was sent it.
    pub fn stop_keeping(&mut self, path: &str) -> Result<(), String> {
        if self.busy() {
            return self.refuse(t!("refuse.wait_removal"));
        }
        let kept = self.layout.as_ref().map(|l| l.kept().paths()).unwrap_or_default();
        let Some(found) = kept.iter().find(|p| p.to_string_lossy() == path).cloned() else {
            return self.refuse(i18n::text(NOT_LISTED));
        };
        self.change_kept(|kept| kept.take_off(&found))?;
        self.say(t!("note.unkept", name = name(&found)));
        Ok(())
    }

    fn change_kept(&mut self, change: impl FnOnce(&mut Kept) -> Result<(), String>) -> Result<(), String> {
        let Some(layout) = &mut self.layout else { return self.refuse(t!("note.still_working")) };
        change(layout.kept_mut()).or_else(|why| self.refuse(why))?;
        // A confirmation on screen was for the list as it was.
        self.pending = None;
        if let Some(layout) = &self.layout {
            self.basket.retain(|p| !layout.kept().touches(&p.item.path));
        }
        self.dirty = true;
        Ok(())
    }

    // ---- settings ------------------------------------------------------------------

    /// Reads the settings kept in `file`, and keeps every change there. Without
    /// a file they last until spacehound closes.
    pub fn with_settings(mut self, file: Option<PathBuf>) -> Engine {
        if let Some(file) = &file {
            self.settings = Settings::load_from(file);
        }
        self.settings_file = file;
        self
    }

    pub fn theme(&self) -> Theme {
        self.settings.theme
    }

    pub fn set_theme(&mut self, theme: Theme) -> Result<(), String> {
        self.settings.theme = theme;
        self.keep_settings()
    }

    pub fn set_language(&mut self, id: &str) -> Result<(), String> {
        let id = settings::parse_language(id).or_else(|why| self.refuse(why))?;
        self.settings.language = id.to_string();
        self.keep_settings()
    }

    /// The language the window speaks: the one chosen in the settings, else
    /// the one Windows uses.
    pub fn language(&self) -> Lang {
        self.settings.lang()
    }

    /// The first-run tour was closed: it is not shown again on its own.
    pub fn tour_seen(&mut self) -> Result<(), String> {
        if self.settings.toured {
            return Ok(());
        }
        self.settings.toured = true;
        self.keep_settings()
    }

    /// Saves the settings. The change holds for this session even when it cannot be saved.
    fn keep_settings(&mut self) -> Result<(), String> {
        let Some(file) = self.settings_file.clone() else { return Ok(()) };
        self.settings.save_to(&file).or_else(|why| self.refuse(t!("refuse.settings_not_saved", why = why)))
    }
}
