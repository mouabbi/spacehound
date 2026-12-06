//! The words both apps show, in English and French.
//!
//! Every sentence lives once, by id, in `i18n/en.txt` (the source) and
//! `i18n/fr.txt`: the core, the terminal app and the window all read them
//! from here, so the same fact is said with the same words everywhere. The
//! window gets the whole catalog for its language through [`catalog`].
//!
//! A file holds `id = text` lines; `{name}` is filled in by [`t!`], and an id
//! with `.one` and `.other` forms is picked by a count with [`tn!`]. French
//! says "0 jour" where English says "0 days", so each language has its rule.
//!
//! The language is set once for the process ([`set`]); a test can show
//! another on its own thread with [`scoped`] without changing the others.

use std::cell::Cell;
use std::collections::HashMap;
use std::fmt::Display;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU8, Ordering};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Lang {
    #[default]
    En,
    Fr,
}

impl Lang {
    pub const ALL: [Lang; 2] = [Lang::En, Lang::Fr];

    /// "en", "fr": what `--lang` and the window's settings use.
    pub fn id(self) -> &'static str {
        match self {
            Lang::En => "en",
            Lang::Fr => "fr",
        }
    }

    /// The language's own name, for a list of languages: "English", "Français".
    pub fn name(self) -> &'static str {
        match self {
            Lang::En => "English",
            Lang::Fr => "Français",
        }
    }

    /// Reads "en" or "fr", or a full tag like "fr-CA".
    pub fn parse(text: &str) -> Option<Lang> {
        let primary = text.split(['-', '_']).next().unwrap_or("").to_ascii_lowercase();
        Lang::ALL.into_iter().find(|lang| lang.id() == primary)
    }

    /// French for any French Windows (France, Belgium, Canada, Switzerland...),
    /// English otherwise. A LANGID's low ten bits name the language; 0x0C is French.
    pub fn from_langid(langid: u16) -> Lang {
        if langid & 0x3ff == 0x0c { Lang::Fr } else { Lang::En }
    }

    /// The language Windows shows its menus in, as far as spacehound speaks it.
    pub fn system() -> Lang {
        crate::sys::ui_language().map(Lang::from_langid).unwrap_or_default()
    }

    fn from_u8(n: u8) -> Lang {
        if n == 1 { Lang::Fr } else { Lang::En }
    }

    fn file(self) -> &'static str {
        match self {
            Lang::En => include_str!("i18n/en.txt"),
            Lang::Fr => include_str!("i18n/fr.txt"),
        }
    }

    /// The id with the form a count of `n` takes: French keeps 0 and 1
    /// singular ("0 jour"), English only 1 ("0 days").
    fn plural_form(self, n: i64) -> &'static str {
        let one = match self {
            Lang::En => n == 1,
            Lang::Fr => (0..=1).contains(&n),
        };
        if one { "one" } else { "other" }
    }

    /// "." or ",": what goes between the whole number and the decimals.
    pub fn decimal(self) -> char {
        match self {
            Lang::En => '.',
            Lang::Fr => ',',
        }
    }
}

static CURRENT: AtomicU8 = AtomicU8::new(0);

thread_local! {
    static SCOPED: Cell<Option<Lang>> = const { Cell::new(None) };
}

/// Sets the language for the whole process.
pub fn set(lang: Lang) {
    CURRENT.store(lang as u8, Ordering::Relaxed);
}

/// The language words come out in on this thread.
pub fn current() -> Lang {
    SCOPED.get().unwrap_or_else(|| Lang::from_u8(CURRENT.load(Ordering::Relaxed)))
}

/// Runs `f` with words in `lang` on this thread only, then puts back what was
/// there: tests in both languages can run side by side.
pub fn scoped<R>(lang: Lang, f: impl FnOnce() -> R) -> R {
    let before = SCOPED.replace(Some(lang));
    struct Restore(Option<Lang>);
    impl Drop for Restore {
        fn drop(&mut self) {
            SCOPED.set(self.0);
        }
    }
    let _restore = Restore(before);
    f()
}

/// Reads `id = text` lines; `#` starts a comment line. `\n` in a text is a
/// line break.
fn parse(file: &'static str) -> HashMap<&'static str, String> {
    file.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .filter_map(|line| line.split_once(" = ").or_else(|| line.strip_suffix(" =").map(|id| (id, ""))))
        .map(|(id, text)| (id.trim(), text.replace("\\n", "\n")))
        .collect()
}

fn table(lang: Lang) -> &'static HashMap<&'static str, String> {
    static TABLES: [OnceLock<HashMap<&'static str, String>>; 2] = [OnceLock::new(), OnceLock::new()];
    TABLES[lang as usize].get_or_init(|| parse(lang.file()))
}

/// The text for an id in `lang`, the English one when that language lacks
/// it, or the id itself when no language has it, so a slip shows rather than
/// leaving a hole.
pub fn text_in(lang: Lang, id: &str) -> &'static str {
    match table(lang).get(id).or_else(|| table(Lang::En).get(id)) {
        Some(text) => text.as_str(),
        // Leaked once per unknown id at most in practice: ids are literals.
        None => Box::leak(id.to_string().into_boxed_str()),
    }
}

/// The text for an id in the current language.
pub fn text(id: &str) -> &'static str {
    text_in(current(), id)
}

/// The id's `.one` or `.other` text for a count of `n`.
pub fn plural(id: &str, n: i64) -> &'static str {
    let lang = current();
    text_in(lang, &format!("{id}.{}", lang.plural_form(n)))
}

/// Puts each value where its `{name}` is.
pub fn fill(template: &str, args: &[(&str, &dyn Display)]) -> String {
    let mut out = String::with_capacity(template.len() + 16);
    let mut rest = template;
    while let Some(start) = rest.find('{') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        match after.find('}').map(|end| (&after[..end], end)) {
            Some((name, end)) if args.iter().any(|(key, _)| *key == name) => {
                let (_, value) = args.iter().find(|(key, _)| *key == name).unwrap();
                let value = value.to_string();
                elide(&mut out, &value);
                out.push_str(&value);
                rest = &after[end + 1..];
            }
            _ => {
                out.push('{');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// French writes "d'Opera", not "de Opera": a "de " just before a filled-in
/// name that starts with a vowel loses its "e". English texts never end a
/// word in "de " before a hole, so this never touches them.
fn elide(out: &mut String, value: &str) {
    let vowel = value.chars().next().is_some_and(|c| "aeiouAEIOUéÉèÈêÊàÀâÂîÎôÔûÛ".contains(c));
    let word_start = |cut: usize| out[..cut].chars().next_back().is_none_or(|c| c == ' ' || c == '\'' || c == '(');
    if vowel && (out.ends_with("de ") || out.ends_with("De ")) && word_start(out.len() - 3) {
        let cut = out.len() - 2;
        out.truncate(cut);
        out.push('\'');
    }
}

/// Every id and its text in a language, English filling any gap: what the
/// window's own words are looked up in.
pub fn catalog(lang: Lang) -> HashMap<&'static str, &'static str> {
    let mut all: HashMap<&'static str, &'static str> = table(Lang::En).iter().map(|(id, text)| (*id, text.as_str())).collect();
    all.extend(table(lang).iter().map(|(id, text)| (*id, text.as_str())));
    all
}

/// `t!("id")` is the text in the current language (`&'static str`);
/// `t!("id", name = value)` fills in `{name}` (a `String`).
#[macro_export]
macro_rules! t {
    ($id:literal) => {
        $crate::i18n::text($id)
    };
    ($id:literal, $($name:ident = $value:expr),+ $(,)?) => {
        $crate::i18n::fill($crate::i18n::text($id), &[$((stringify!($name), &$value as &dyn ::std::fmt::Display)),+])
    };
}

/// `tn!("id", n)` picks `id.one` or `id.other` for the count and fills in
/// `{n}`, and any other `{name}` given.
#[macro_export]
macro_rules! tn {
    ($id:literal, $n:expr $(, $name:ident = $value:expr)* $(,)?) => {{
        let n = $n as i64;
        $crate::i18n::fill($crate::i18n::plural($id, n), &[("n", &n as &dyn ::std::fmt::Display) $(, (stringify!($name), &$value as &dyn ::std::fmt::Display))*])
    }};
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    fn ids(lang: Lang) -> BTreeSet<&'static str> {
        table(lang).keys().copied().collect()
    }

    /// The `{name}`s a text uses.
    fn holes(text: &str) -> BTreeSet<String> {
        text.split('{').skip(1).filter_map(|part| part.split_once('}')).map(|(name, _)| name.to_string()).collect()
    }

    #[test]
    fn every_english_text_has_a_french_one() {
        let missing: Vec<_> = ids(Lang::En).difference(&ids(Lang::Fr)).copied().collect();
        assert!(missing.is_empty(), "missing in fr.txt: {missing:?}");
        let extra: Vec<_> = ids(Lang::Fr).difference(&ids(Lang::En)).copied().collect();
        assert!(extra.is_empty(), "in fr.txt but not en.txt: {extra:?}");
    }

    #[test]
    fn translations_fill_the_same_holes() {
        for id in ids(Lang::En) {
            let (en, fr) = (text_in(Lang::En, id), text_in(Lang::Fr, id));
            assert_eq!(holes(en), holes(fr), "{id}: {en} / {fr}");
            assert!(fr.trim() == fr && !fr.contains("  "), "{id}: stray spaces in {fr:?}");
        }
    }

    #[test]
    fn plural_ids_have_both_forms() {
        for lang in Lang::ALL {
            for id in ids(lang) {
                if let Some(base) = id.strip_suffix(".one") {
                    assert!(table(lang).contains_key(format!("{base}.other").as_str()), "{} {base}.other", lang.id());
                }
                if let Some(base) = id.strip_suffix(".other") {
                    assert!(table(lang).contains_key(format!("{base}.one").as_str()), "{} {base}.one", lang.id());
                }
            }
        }
    }

    /// Every id the source asks for, in Rust (`t!`, `tn!`, `text`) or in the
    /// window's script (`t(`, `tn(`, `data-t`), is in the English file.
    #[test]
    fn every_id_the_code_uses_exists() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let mut files = Vec::new();
        let mut stack = vec![root.join("core/src"), root.join("cli/src"), root.join("desktop/src"), root.join("desktop/ui")];
        while let Some(dir) = stack.pop() {
            for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    stack.push(path);
                } else if path.extension().is_some_and(|e| e == "rs" || e == "js" || e == "html") && !path.ends_with("i18n.rs") {
                    files.push(path);
                }
            }
        }
        let known = ids(Lang::En);
        let mut unknown = Vec::new();
        let mut used = 0;
        for file in &files {
            let source = std::fs::read_to_string(file).unwrap();
            for opener in ["t!(\"", "tn!(\"", "t(\"", "tn(\"", "data-t=\"", "data-t-title=\"", "data-t-label=\"", "data-t-hint=\""] {
                for (at, _) in source.match_indices(opener) {
                    let before = source[..at].chars().next_back();
                    if before.is_some_and(|c| c.is_alphanumeric() || c == '_' || c == '.') {
                        continue;
                    }
                    let rest = &source[at + opener.len()..];
                    let id = &rest[..rest.find('"').unwrap()];
                    used += 1;
                    let plural = opener.starts_with("tn");
                    let found = if plural { known.contains(format!("{id}.other").as_str()) } else { known.contains(id) };
                    if !found && !id.contains('{') && !id.is_empty() {
                        unknown.push(format!("{}: {id}", file.file_name().unwrap().to_string_lossy()));
                    }
                }
            }
        }
        assert!(used > 100, "found only {used} uses");
        assert!(unknown.is_empty(), "ids not in en.txt: {unknown:#?}");
    }

    #[test]
    fn languages_come_from_windows_or_a_tag() {
        assert_eq!(Lang::from_langid(0x040c), Lang::Fr, "French (France)");
        assert_eq!(Lang::from_langid(0x0c0c), Lang::Fr, "French (Canada)");
        assert_eq!(Lang::from_langid(0x080c), Lang::Fr, "French (Belgium)");
        assert_eq!(Lang::from_langid(0x0409), Lang::En);
        assert_eq!(Lang::from_langid(0x0407), Lang::En, "German falls back to English");
        assert_eq!(Lang::parse("fr"), Some(Lang::Fr));
        assert_eq!(Lang::parse("fr-CA"), Some(Lang::Fr));
        assert_eq!(Lang::parse("EN"), Some(Lang::En));
        assert_eq!(Lang::parse("de"), None);
        assert_eq!(Lang::parse(""), None);
    }

    #[test]
    fn fills_and_counts() {
        assert_eq!(fill("{a} and {b}", &[("a", &1), ("b", &"two")]), "1 and two");
        assert_eq!(fill("{a} {unknown} {", &[("a", &1)]), "1 {unknown} {");
        // French elides "de" before a vowel, and only there.
        assert_eq!(fill("Cache de {app}", &[("app", &"Opera")]), "Cache d'Opera");
        assert_eq!(fill("Cache de {app}", &[("app", &"Chrome")]), "Cache de Chrome");
        assert_eq!(fill("monde {app}", &[("app", &"Opera")]), "monde Opera");
        assert_eq!(fill("{n} de {app}", &[("n", &3), ("app", &"8 Go")]), "3 de 8 Go");
        scoped(Lang::En, || {
            assert_eq!(crate::tn!("time.days", 1), "1 day");
            assert_eq!(crate::tn!("time.days", 0), "0 days");
        });
        scoped(Lang::Fr, || {
            assert_eq!(crate::tn!("time.days", 0), "0 jour");
            assert_eq!(crate::tn!("time.days", 1), "1 jour");
            assert_eq!(crate::tn!("time.days", 3), "3 jours");
            assert_eq!(current(), Lang::Fr);
        });
        assert_eq!(current(), Lang::En, "put back after the scope");
    }
}
