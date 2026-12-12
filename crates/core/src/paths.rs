//! Windows paths compare without regard to case. Everything that matches one
//! path against another goes through a lowercase key made here.

use std::path::Path;

/// Lowercase, backslashes only, no trailing backslash except on a drive
/// root. The `\\?\` spelling of a drive path or share is read as the plain
/// one (`\\?\C:\x` is `c:\x`), so it matches the same folders.
pub fn key(path: &Path) -> String {
    let mut text = path.to_string_lossy().replace('/', "\\").to_lowercase();
    if let Some(rest) = text.strip_prefix(r"\\?\unc\") {
        text = format!(r"\\{rest}");
    } else if let Some(rest) = text.strip_prefix(r"\\?\")
        && rest.as_bytes().get(1) == Some(&b':')
    {
        text = rest.to_string();
    }
    while text.len() > 3 && text.ends_with('\\') {
        text.pop();
    }
    text
}

/// True when a path could lead somewhere other than its plain reading: it
/// goes up with `..` (`Downloads\..\..\Windows` is not inside Downloads),
/// has a part named `.` or `..` that Windows would keep as a name in a
/// `\\?\` path, or uses a device form (`\\.\`, `\\?\GLOBALROOT`,
/// `\\?\Volume{…}`) whose place no key can tell. Nothing such is ever removed.
pub fn is_odd_form(path: &Path) -> bool {
    use std::path::{Component, Prefix};
    path.components().any(|part| match part {
        Component::ParentDir => true,
        Component::Normal(name) => name == "." || name == "..",
        Component::Prefix(prefix) => {
            !matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_) | Prefix::UNC(..) | Prefix::VerbatimUNC(..))
        }
        _ => false,
    }) || {
        // Off Windows `Component` knows no prefixes and no `\`: read the text.
        let text = path.to_string_lossy().replace('/', "\\");
        text.split('\\').any(|part| part == "..")
            || ((text.starts_with(r"\\?\") || text.starts_with(r"\\.\")) && {
                let rest = &text[4..];
                let disk = rest.as_bytes().get(1) == Some(&b':');
                !disk && !rest.to_ascii_lowercase().starts_with(r"unc\")
            })
    }
}

/// True when `child` is strictly inside the folder `parent` (both keys).
pub fn inside(child: &str, parent: &str) -> bool {
    if parent.ends_with('\\') {
        child.len() > parent.len() && child.starts_with(parent)
    } else {
        child.len() > parent.len() + 1 && child.starts_with(parent) && child.as_bytes()[parent.len()] == b'\\'
    }
}

/// True when `child` is `parent` itself or inside it (both keys).
pub fn at_or_inside(child: &str, parent: &str) -> bool {
    child == parent || inside(child, parent)
}

/// The last part of a path, or the whole path for a drive root.
pub fn name(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| path.to_string_lossy().into_owned())
}

/// `path` relative to the folder `from`, e.g. `a\b\model.bin`.
pub fn relative(from: &Path, path: &Path) -> String {
    match path.strip_prefix(from) {
        Ok(rest) if !rest.as_os_str().is_empty() => rest.to_string_lossy().into_owned(),
        _ => path.to_string_lossy().into_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_ignore_case_and_trailing_slashes() {
        assert_eq!(key(Path::new("C:\\Users\\Mo\\")), "c:\\users\\mo");
        assert_eq!(key(Path::new("C:\\")), "c:\\");
    }

    #[test]
    fn verbatim_paths_have_the_plain_key() {
        assert_eq!(key(Path::new(r"\\?\C:\Users\Mo\")), r"c:\users\mo");
        assert_eq!(key(Path::new(r"\\?\C:\")), r"c:\");
        assert_eq!(key(Path::new(r"\\?\UNC\Server\Share\a")), r"\\server\share\a");
        assert_eq!(key(Path::new(r"\\?\Volume{1}\a")), r"\\?\volume{1}\a", "no plain spelling: matches nothing");
    }

    #[test]
    fn spots_paths_that_lead_elsewhere() {
        assert!(is_odd_form(Path::new(r"C:\Users\me\Downloads\..\..\Windows")));
        assert!(is_odd_form(Path::new("C:/Users/me/Downloads/../../Windows")));
        assert!(is_odd_form(Path::new(r"\\?\C:\Users\me\..\Windows")));
        assert!(is_odd_form(Path::new(r"\\.\C:\Windows")));
        assert!(is_odd_form(Path::new(r"\\?\GLOBALROOT\Device\HarddiskVolume1\x")));
        assert!(is_odd_form(Path::new(r"\\?\Volume{0000}\x")));
        assert!(!is_odd_form(Path::new(r"C:\Users\me\Downloads\setup.exe")));
        assert!(!is_odd_form(Path::new(r"\\?\C:\Users\me\node_modules")));
        assert!(!is_odd_form(Path::new(r"\\?\UNC\server\share\x")));
        assert!(!is_odd_form(Path::new(r"C:\Users\me\..hidden\a..b")));
        // `inside` alone would let it through: that is why removal checks the form too.
        let sneaky = key(Path::new(r"C:\Users\me\Downloads\..\..\Windows"));
        assert!(inside(&sneaky, r"c:\users\me\downloads"));
    }

    #[test]
    fn inside_checks_whole_names() {
        assert!(inside("c:\\users\\mo\\a", "c:\\users\\mo"));
        assert!(!inside("c:\\users\\mohamed", "c:\\users\\mo"));
        assert!(!inside("c:\\users\\mo", "c:\\users\\mo"));
        assert!(inside("c:\\windows", "c:\\"));
    }
}
