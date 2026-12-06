//! Opening what Windows already offers: an app's own uninstaller, a page of
//! Settings, Disk Cleanup, and spacehound itself as administrator. Each goes
//! through ShellExecuteW, the way Explorer opens things: Windows asks for
//! administrator rights itself when the program needs them, and nothing here
//! removes anything on its own.

/// Something to open. Only these, never a path or text from the window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Launch {
    /// An uninstall command line, as the app listed it with Windows.
    Command(String),
    /// A Settings page ("ms-settings:storagesense").
    Page(&'static str),
    /// A program Windows ships, with its arguments.
    Program(&'static str, String),
}

/// Splits a command line into the program and the rest:
/// `"C:\App\Update.exe" --uninstall`, `C:\Program Files\App\unins000.exe /S`,
/// `MsiExec.exe /X{...}`.
pub fn split_command(command: &str) -> (String, String) {
    let command = command.trim();
    if let Some(rest) = command.strip_prefix('"') {
        return match rest.split_once('"') {
            Some((program, args)) => (program.to_string(), args.trim().to_string()),
            None => (rest.to_string(), String::new()),
        };
    }
    // Unquoted paths may hold spaces: the program ends at the first ".exe"
    // that ends a word.
    let lower = command.to_ascii_lowercase();
    for (at, _) in lower.match_indices(".exe") {
        let (program, args) = command.split_at(at + 4);
        if args.is_empty() || args.starts_with(' ') {
            return (program.to_string(), args.trim().to_string());
        }
    }
    match command.split_once(' ') {
        Some((program, args)) => (program.to_string(), args.trim().to_string()),
        None => (command.to_string(), String::new()),
    }
}

/// Opens it. Returns once Windows has started it (or the person said no to
/// the administrator prompt), not when it finishes.
pub fn launch(what: &Launch) -> Result<(), String> {
    match what {
        Launch::Command(command) => {
            let (program, args) = split_command(command);
            if program.is_empty() {
                return Err(spacehound_core::t!("shell.no_uninstaller").into());
            }
            execute(None, &program, &args)
        }
        Launch::Page(uri) => execute(None, uri, ""),
        Launch::Program(program, args) => execute(None, program, args),
    }
}

/// Starts this program again as administrator, with the same arguments.
/// Windows asks the person first; saying no is an error.
pub fn restart_as_admin() -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let args: Vec<String> = std::env::args().skip(1).map(|a| quote(&a)).collect();
    execute(Some("runas"), &exe.to_string_lossy(), &args.join(" "))
}

/// An argument as the command line reads it back.
fn quote(arg: &str) -> String {
    if !arg.is_empty() && !arg.contains([' ', '\t', '"']) {
        return arg.to_string();
    }
    format!("\"{}\"", arg.replace('"', "\\\""))
}

/// True when spacehound runs as administrator already.
pub fn is_elevated() -> bool {
    #[cfg(windows)]
    {
        // SAFETY: no arguments; returns a BOOL.
        unsafe { ffi::IsUserAnAdmin() != 0 }
    }
    #[cfg(not(windows))]
    false
}

#[cfg(windows)]
mod ffi {
    use std::ffi::c_void;

    #[link(name = "shell32")]
    unsafe extern "system" {
        pub fn ShellExecuteW(
            hwnd: *mut c_void,
            operation: *const u16,
            file: *const u16,
            parameters: *const u16,
            directory: *const u16,
            show: i32,
        ) -> isize;
        pub fn IsUserAnAdmin() -> i32;
    }
}

#[cfg(windows)]
fn execute(verb: Option<&str>, file: &str, args: &str) -> Result<(), String> {
    const SW_SHOWNORMAL: i32 = 1;
    let wide = |text: &str| text.encode_utf16().chain(std::iter::once(0)).collect::<Vec<u16>>();
    let verb = verb.map(wide);
    let (file, args) = (wide(file), wide(args));
    // SAFETY: every string is nul-terminated and outlives the call; null is allowed for the rest.
    let code = unsafe {
        ffi::ShellExecuteW(
            std::ptr::null_mut(),
            verb.as_ref().map_or(std::ptr::null(), |v| v.as_ptr()),
            file.as_ptr(),
            args.as_ptr(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        )
    };
    match code {
        c if c > 32 => Ok(()),
        // SE_ERR_ACCESSDENIED: also what a "No" to the administrator prompt returns.
        5 => Err(spacehound_core::t!("shell.denied").into()),
        2 | 3 => Err(spacehound_core::t!("shell.gone").into()),
        c => Err(spacehound_core::t!("shell.failed", code = c)),
    }
}

#[cfg(not(windows))]
fn execute(_verb: Option<&str>, _file: &str, _args: &str) -> Result<(), String> {
    Err(spacehound_core::t!("shell.only_windows").into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_uninstall_commands_the_way_windows_lists_them() {
        let split = split_command;
        let s = |a: &str, b: &str| (a.to_string(), b.to_string());
        assert_eq!(
            split(r#""C:\Users\mo\AppData\Local\Discord\Update.exe" --uninstall"#),
            s(r"C:\Users\mo\AppData\Local\Discord\Update.exe", "--uninstall")
        );
        assert_eq!(split(r"C:\Program Files\Some App\unins000.exe /SILENT"), s(r"C:\Program Files\Some App\unins000.exe", "/SILENT"));
        assert_eq!(split(r"C:\Program Files\Some App\uninstall.exe"), s(r"C:\Program Files\Some App\uninstall.exe", ""));
        assert_eq!(split("MsiExec.exe /X{1234-5678}"), s("MsiExec.exe", "/X{1234-5678}"));
        assert_eq!(split(r#""C:\App\remove.exe""#), s(r"C:\App\remove.exe", ""));
        // ".exe" inside a folder name is not the end of the program.
        assert_eq!(split(r"C:\Program Files\a.exes\run.exe -x"), s(r"C:\Program Files\a.exes\run.exe", "-x"));
        assert_eq!(split("  "), s("", ""));
    }

    #[test]
    fn quotes_arguments_with_spaces() {
        assert_eq!(quote("--demo"), "--demo");
        assert_eq!(quote("a b"), "\"a b\"");
        assert_eq!(quote(""), "\"\"");
    }
}
