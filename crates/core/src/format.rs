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

/// Replaces the home folder with ~ so paths stay short.
pub fn tilde(path: &Path, home: &Path) -> String {
    let text = path.to_string_lossy();
    let home_text = home.to_string_lossy();
    if home_text.is_empty() {
        return text.into_owned();
    }
    let lower = text.to_lowercase();
    let home_lower = home_text.to_lowercase();
    if lower == home_lower {
        return "~".into();
    }
    if lower.starts_with(&home_lower) && lower.as_bytes().get(home_lower.len()) == Some(&b'\\') {
        return format!("~{}", &text[home_text.len()..]);
    }
    text.into_owned()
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
    }
}
