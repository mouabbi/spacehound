//! The console window spacehound runs in: whether Windows opened it just for
//! this process (a double-click in Explorer), and which glyphs its font has.

use std::io::{BufRead, IsTerminal, Write};
use std::sync::atomic::{AtomicBool, Ordering};

/// True when this process is the only one attached to its console. Windows
/// opened the window for it, usually after a double-click in Explorer, and
/// closes it the moment spacehound exits, taking any message with it.
pub fn owns_console() -> bool {
    #[cfg(windows)]
    {
        let mut ids = [0u32; 4];
        // SAFETY: the buffer holds `ids.len()` process ids; Windows writes no more than that.
        let count = unsafe { ffi::GetConsoleProcessList(ids.as_mut_ptr(), ids.len() as u32) };
        count == 1
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// Keeps a console that closes with spacehound open until Enter is pressed,
/// so what was just printed can be read. Never waits in a terminal someone
/// opened, nor when output goes to a pipe or a file.
pub fn hold() {
    if !owns_console() || !std::io::stdout().is_terminal() || !std::io::stdin().is_terminal() {
        return;
    }
    let mut out = std::io::stdout();
    let _ = write!(out, "\nPress Enter to close.");
    let _ = out.flush();
    let _ = std::io::stdin().lock().read_line(&mut String::new());
}

/// Set when the console font may lack the big dot and the small triangle.
static PLAIN: AtomicBool = AtomicBool::new(false);

/// Picks the glyphs for this console. Lucida Console, a default font of the
/// classic console window, has no ● or ▸ and would show boxes; • and ► are
/// in it, in Consolas, and in Windows Terminal's Cascadia.
pub fn pick_glyphs() {
    PLAIN.store(!full_glyphs(), Ordering::Relaxed);
}

/// The lit dot of the meters.
pub fn dot() -> &'static str {
    if PLAIN.load(Ordering::Relaxed) { "•" } else { "●" }
}

/// The marker in front of a folder.
pub fn folder() -> &'static str {
    if PLAIN.load(Ordering::Relaxed) { "►" } else { "▸" }
}

/// True when the terminal can draw ● and ▸: Windows Terminal and other
/// modern terminals fall back to another font for a missing glyph; the
/// classic console window does not, so its font has to be Consolas.
fn full_glyphs() -> bool {
    if std::env::var_os("WT_SESSION").is_some() || std::env::var_os("TERM_PROGRAM").is_some() {
        return true;
    }
    #[cfg(windows)]
    {
        console_font().is_some_and(|face| face.eq_ignore_ascii_case("Consolas"))
    }
    #[cfg(not(windows))]
    {
        true
    }
}

/// The name of the font the console window draws with, when it has one.
#[cfg(windows)]
fn console_font() -> Option<String> {
    use std::os::windows::io::AsRawHandle;
    let mut info =
        ffi::FontInfo { size: size_of::<ffi::FontInfo>() as u32, font: 0, width: 0, height: 0, family: 0, weight: 0, face: [0; 32] };
    // SAFETY: `info` is a CONSOLE_FONT_INFOEX with its size filled in, and the handle is this process's stdout.
    let ok = unsafe { ffi::GetCurrentConsoleFontEx(std::io::stdout().as_raw_handle(), 0, &mut info) };
    if ok == 0 {
        return None;
    }
    let len = info.face.iter().position(|c| *c == 0).unwrap_or(info.face.len());
    Some(String::from_utf16_lossy(&info.face[..len]))
}

#[cfg(windows)]
mod ffi {
    use std::ffi::c_void;

    /// CONSOLE_FONT_INFOEX.
    #[repr(C)]
    pub struct FontInfo {
        pub size: u32,
        pub font: u32,
        pub width: i16,
        pub height: i16,
        pub family: u32,
        pub weight: u32,
        pub face: [u16; 32],
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        pub fn GetConsoleProcessList(ids: *mut u32, count: u32) -> u32;
        pub fn GetCurrentConsoleFontEx(output: *mut c_void, maximum_window: i32, info: *mut FontInfo) -> i32;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Cargo runs the tests from a console it shares, or with no console at all.
    #[test]
    fn a_shared_console_is_not_ours() {
        assert!(!owns_console());
    }
}
