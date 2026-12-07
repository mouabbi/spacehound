//! What the person chose in the window: the theme, the language, and whether
//! the first-run tour was seen. Kept in %LOCALAPPDATA%\spacehound\settings.json,
//! beside the saved scans, so it holds across runs and updates.
//!
//! A file that cannot be read gives the defaults rather than an error: a
//! setting is never worth refusing to start over. Keys this version does not
//! know (written by a newer one) are kept as they are when the file is saved.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use spacehound_core::i18n::Lang;

/// Light or dark, or whatever Windows uses.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Theme {
    /// Follows Windows' own setting, and changes with it.
    #[default]
    System,
    Light,
    Dark,
}

impl Theme {
    /// Reads a theme the window sent ("system", "light", "dark").
    pub fn parse(text: &str) -> Result<Theme, String> {
        serde_json::from_value(Value::String(text.to_string())).map_err(|_| spacehound_core::t!("refuse.unknown_theme", theme = text))
    }

    /// What the window's frame should use: None follows Windows.
    pub fn window(self) -> Option<tauri::Theme> {
        match self {
            Theme::System => None,
            Theme::Light => Some(tauri::Theme::Light),
            Theme::Dark => Some(tauri::Theme::Dark),
        }
    }
}

/// The languages the window can show, as (id, name in that language).
pub fn languages() -> impl Iterator<Item = (&'static str, &'static str)> {
    Lang::ALL.iter().map(|lang| (lang.id(), lang.name()))
}

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub theme: Theme,
    /// One of [`languages`]' ids, one a newer version wrote, or empty to
    /// follow the language Windows shows.
    pub language: String,
    /// The first-run tour was shown and closed, so it is not shown again on its own.
    pub toured: bool,
    /// Keys this version does not know, kept as they were.
    other: Map<String, Value>,
}

impl Default for Settings {
    fn default() -> Settings {
        Settings { theme: Theme::System, language: String::new(), toured: false, other: Map::new() }
    }
}

impl Settings {
    /// Where the settings are kept, or None when Windows names no AppData\Local.
    pub fn file() -> Option<PathBuf> {
        let local = std::env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty())?;
        Some(PathBuf::from(local).join("spacehound").join("settings.json"))
    }

    /// The settings in a file; the defaults for anything missing or unreadable.
    pub fn load_from(file: &Path) -> Settings {
        std::fs::read(file).map(|bytes| Settings::from_json(&bytes)).unwrap_or_default()
    }

    /// Reads each key on its own, so one bad value does not lose the others.
    fn from_json(bytes: &[u8]) -> Settings {
        let Ok(Value::Object(mut map)) = serde_json::from_slice(bytes) else { return Settings::default() };
        let mut settings = Settings::default();
        if let Some(theme) = map.remove("theme").and_then(|v| serde_json::from_value(v).ok()) {
            settings.theme = theme;
        }
        if let Some(Value::String(language)) = map.remove("language").filter(|v| v.as_str().is_some_and(|s| !s.is_empty())) {
            settings.language = language;
        }
        if let Some(Value::Bool(toured)) = map.remove("toured") {
            settings.toured = toured;
        }
        settings.other = map;
        settings
    }

    fn to_json(&self) -> Value {
        let mut map = self.other.clone();
        map.insert("theme".into(), serde_json::to_value(self.theme).unwrap_or(Value::Null));
        // Left out until chosen, so the window keeps following Windows.
        if !self.language.is_empty() {
            map.insert("language".into(), Value::String(self.language.clone()));
        }
        map.insert("toured".into(), Value::Bool(self.toured));
        Value::Object(map)
    }

    /// The language to show: the chosen one when this version knows it, else
    /// the one Windows shows.
    pub fn lang(&self) -> Lang {
        Lang::parse(&self.language).unwrap_or_else(Lang::system)
    }

    /// Writes the settings beside the file, then moves them over it, so a
    /// crash never leaves half a file.
    pub fn save_to(&self, file: &Path) -> Result<(), String> {
        let text = serde_json::to_vec_pretty(&self.to_json()).map_err(|e| e.to_string())?;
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
}

/// Checks a language id the window sent against the ones it can show.
pub fn parse_language(id: &str) -> Result<&'static str, String> {
    languages()
        .find(|(known, _)| *known == id)
        .map(|(known, _)| known)
        .ok_or_else(|| spacehound_core::t!("refuse.unknown_language", language = id))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_file(name: &str) -> PathBuf {
        let base = std::env::temp_dir().join(format!("spacehound-settings-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        base.join("spacehound").join("settings.json")
    }

    #[test]
    fn keeps_the_choices_between_runs() {
        let file = temp_file("keep");
        assert_eq!(Settings::load_from(&file), Settings::default(), "no file yet");
        let chosen = Settings { theme: Theme::Light, toured: true, ..Settings::default() };
        chosen.save_to(&file).unwrap();
        assert_eq!(Settings::load_from(&file), chosen);
        assert!(!file.with_extension("json.tmp").exists());
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(text.contains(r#""theme": "light""#) && text.contains(r#""toured": true"#), "{text}");
        assert!(!text.contains("language"), "no language chosen, so Windows' one is followed: {text}");
        let french = Settings { language: "fr".into(), ..chosen };
        french.save_to(&file).unwrap();
        assert_eq!(Settings::load_from(&file), french);
        assert_eq!(french.lang(), Lang::Fr);
        std::fs::remove_dir_all(file.parent().unwrap().parent().unwrap()).unwrap();
    }

    #[test]
    fn a_bad_file_gives_the_defaults_and_keeps_what_it_can() {
        assert_eq!(Settings::from_json(b"{not json"), Settings::default());
        assert_eq!(Settings::from_json(b"[1, 2]"), Settings::default());
        // One bad value does not lose the others.
        let read = Settings::from_json(br#"{"theme": "purple", "toured": true, "language": 3}"#);
        assert_eq!((read.theme, read.toured, read.language.as_str()), (Theme::System, true, ""));
        let read = Settings::from_json(br#"{"theme": "dark"}"#);
        assert_eq!((read.theme, read.toured), (Theme::Dark, false));
    }

    #[test]
    fn keys_from_a_newer_version_survive_a_save() {
        let file = temp_file("newer");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, br#"{"theme": "dark", "language": "fr", "density": "compact"}"#).unwrap();
        let mut settings = Settings::load_from(&file);
        assert_eq!(settings.language, "fr");
        settings.toured = true;
        settings.save_to(&file).unwrap();
        let back: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        assert_eq!(back["density"], "compact");
        assert_eq!((back["theme"].as_str(), back["toured"].as_bool()), (Some("dark"), Some(true)));
        std::fs::remove_dir_all(file.parent().unwrap().parent().unwrap()).unwrap();
    }

    #[test]
    fn the_language_follows_windows_until_chosen() {
        assert_eq!(Settings::default().lang(), Lang::system());
        let newer = Settings { language: "de".into(), ..Settings::default() };
        assert_eq!(newer.lang(), Lang::system(), "a language this version cannot show");
        let english = Settings { language: "en".into(), ..Settings::default() };
        assert_eq!(english.lang(), Lang::En);
    }

    #[test]
    fn reads_what_the_window_sends() {
        assert_eq!(Theme::parse("light"), Ok(Theme::Light));
        assert_eq!(Theme::parse("system"), Ok(Theme::System));
        assert!(Theme::parse("Light").is_err());
        assert!(Theme::parse("../x").is_err());
        assert_eq!(parse_language("en"), Ok("en"));
        assert_eq!(parse_language("fr"), Ok("fr"));
        assert!(parse_language("xx").is_err());
        assert!(parse_language("").is_err());
        assert_eq!(languages().collect::<Vec<_>>(), [("en", "English"), ("fr", "Français")]);
        assert_eq!(Theme::Dark.window(), Some(tauri::Theme::Dark));
        assert_eq!(Theme::System.window(), None);
    }
}
