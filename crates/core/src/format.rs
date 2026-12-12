use std::path::Path;

use crate::i18n::current;
use crate::t;

const GB: f64 = 1e9;
const MB: f64 = 1e6;

/// A number with one decimal and the language's separator: "12.3", "12,3".
fn one_decimal(n: f64) -> String {
    format!("{n:.1}").replace('.', &current().decimal().to_string())
}

/// Decimal gigabytes with one decimal, the way drive makers count ("12.3 GB",
/// in French "12,3 Go" as Explorer writes it).
pub fn gb(bytes: u64) -> String {
    t!("size.gb", n = one_decimal(bytes as f64 / GB))
}

/// Whole gigabytes, for a drive's capacity ("512 GB").
pub fn capacity(bytes: u64) -> String {
    t!("size.gb", n = (bytes as f64 / GB).round() as u64)
}

/// GB, MB or KB, for lists where small items matter.
pub fn size(bytes: u64) -> String {
    let b = bytes as f64;
    if b >= GB {
        gb(bytes)
    } else if b >= MB {
        t!("size.mb", n = (b / MB).round() as u64)
    } else {
        t!("size.kb", n = (b / 1e3).round() as u64)
    }
}

/// "61%" ("61 %" in French).
pub fn pct(part: u64, whole: u64) -> String {
    let n = if whole == 0 { 0 } else { ((part as f64 / whole as f64) * 100.0).round() as u64 };
    t!("size.pct", n = n)
}

/// Replaces the home folder with ~ so paths stay short. Compares letter by
/// letter without regard to case, and cuts the path only where its own
/// letters end: a lowercase form can be longer or shorter in bytes than the
/// name it came from (`İ`, `ẞ`), so no offset is taken from it.
pub fn tilde(path: &Path, home: &Path) -> String {
    let text = path.to_string_lossy();
    let home_text = home.to_string_lossy();
    let home_text = home_text.trim_end_matches(['\\', '/']);
    if home_text.is_empty() {
        return text.into_owned();
    }
    let mut rest = text.char_indices();
    for wanted in home_text.chars() {
        match rest.next() {
            Some((_, c)) if same_letter(c, wanted) => {}
            _ => return text.into_owned(),
        }
    }
    let after = rest.next();
    match after {
        None => "~".into(),
        Some((at, '\\' | '/')) if text[at..].len() > 1 => format!("~{}", &text[at..]),
        Some((_, '\\' | '/')) => "~".into(),
        Some(_) => text.into_owned(),
    }
}

/// True when two letters are the same but for case, the way Windows
/// matches names.
fn same_letter(a: char, b: char) -> bool {
    a == b || a.to_lowercase().eq(b.to_lowercase()) || a.to_uppercase().eq(b.to_uppercase())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes() {
        assert_eq!(gb(12_345_000_000), "12.3 GB");
        assert_eq!(size(512_000_000), "512 MB");
        assert_eq!(size(2_000), "2 KB");
        assert_eq!(capacity(511_900_000_000), "512 GB");
        assert_eq!(pct(1, 4), "25%");
        assert_eq!(pct(1, 0), "0%");
    }

    #[test]
    fn french_sizes_use_a_comma_and_octets() {
        crate::i18n::scoped(crate::i18n::Lang::Fr, || {
            assert_eq!(gb(12_345_000_000), "12,3 Go");
            assert_eq!(gb(0), "0,0 Go");
            assert_eq!(size(512_000_000), "512 Mo");
            assert_eq!(size(2_000), "2 Ko");
            assert_eq!(capacity(511_900_000_000), "512 Go");
            assert_eq!(pct(1, 4), "25 %");
        });
    }

    #[test]
    fn tilde_shortens_home() {
        let home = Path::new("C:\\Users\\Mo");
        assert_eq!(tilde(Path::new("C:\\Users\\Mo\\Downloads"), home), "~\\Downloads");
        assert_eq!(tilde(Path::new("c:\\users\\mo"), home), "~");
        assert_eq!(tilde(Path::new("C:\\Users\\Mohamed"), home), "C:\\Users\\Mohamed");
        assert_eq!(tilde(Path::new("C:\\Users\\Mo\\"), home), "~");
        assert_eq!(tilde(Path::new("D:\\Data"), home), "D:\\Data");
        assert_eq!(tilde(Path::new("C:\\Users\\Mo\\a"), Path::new("C:\\Users\\Mo\\")), "~\\a");
        assert_eq!(tilde(Path::new("C:\\Users"), home), "C:\\Users", "shorter than home");
    }

    #[test]
    fn tilde_never_cuts_inside_a_letter() {
        // "İ" (2 bytes) lowercases to "i̇" (3 bytes): an offset from the
        // lowercase text would land inside a letter and panic.
        let home = Path::new("C:\\Users\\İlker");
        assert_eq!(tilde(Path::new("C:\\Users\\İlker\\Vidéos\\été.mp4"), home), "~\\Vidéos\\été.mp4");
        assert_eq!(tilde(Path::new("c:\\users\\İLKER"), home), "~");
        // "ẞ" (3 bytes) lowercases to "ß" (2 bytes).
        let home = Path::new("C:\\Users\\GROẞ");
        assert_eq!(tilde(Path::new("C:\\Users\\GROẞ\\Bilder"), home), "~\\Bilder");
        assert_eq!(tilde(Path::new("C:\\Users\\groß\\Bilder"), home), "~\\Bilder");
        // Two letters 1 byte shorter each: the old byte offset cut "é" in half.
        assert_eq!(tilde(Path::new("C:\\Users\\ßß\\é"), Path::new("C:\\Users\\ẞẞ")), "~\\é");
        // Non-ASCII paths that do not match stay whole.
        assert_eq!(tilde(Path::new("C:\\Users\\İl\\é"), home), "C:\\Users\\İl\\é");
        for path in ["C:\\Users\\Ǆ", "C:\\Users\\İ", "C:\\Usersé", "é"] {
            let _ = tilde(Path::new(path), Path::new("C:\\Users\\İlker"));
        }
    }
}
