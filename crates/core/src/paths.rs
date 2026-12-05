//! Windows paths compare without regard to case. Everything that matches one
//! path against another goes through a lowercase key made here.

use std::path::Path;

/// Lowercase, backslashes only, no trailing backslash except on a drive root.
pub fn key(path: &Path) -> String {
    let mut text = path.to_string_lossy().replace('/', "\\").to_lowercase();
    while text.len() > 3 && text.ends_with('\\') {
        text.pop();
    }
    text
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
    fn inside_checks_whole_names() {
        assert!(inside("c:\\users\\mo\\a", "c:\\users\\mo"));
        assert!(!inside("c:\\users\\mohamed", "c:\\users\\mo"));
        assert!(!inside("c:\\users\\mo", "c:\\users\\mo"));
        assert!(inside("c:\\windows", "c:\\"));
    }
}
