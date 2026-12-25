//! The settings kept between runs: dry run, theme, language, the tour.

use std::path::PathBuf;

use spacehound_core::i18n::Lang;
use spacehound_core::t;

use super::Engine;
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
