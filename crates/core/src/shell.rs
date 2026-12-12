//! Opening what Windows already offers: an app's own uninstaller, a page of
//! Settings, Disk Cleanup, and spacehound itself as administrator. Both apps
//! use this one module.
//!
//! Everything goes through ShellExecuteW, the way Explorer opens things:
//! Windows asks for administrator rights itself when the program needs them,
//! and nothing here removes anything on its own. Programs Windows ships are
//! started by their full path in System32, never looked up on the PATH.
//! This crate's own tests never start anything; the apps' tests go through a
//! stand-in they pass instead of [`launch`].

/// Opens Settings › Apps › Installed apps.
pub const APPS_SETTINGS: &str = "ms-settings:appsfeatures";
/// Opens Settings › System › Storage, where Storage Sense and its cleanup are.
pub const STORAGE_SENSE: &str = "ms-settings:storagesense";
/// Disk Cleanup, in System32.
pub const DISK_CLEANUP: &str = "cleanmgr.exe";

/// Something to open. Only these, never a path or text from the screen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Launch {
    /// An uninstall command line, as the app listed it with Windows.
    Command(String),
    /// A Settings page ("ms-settings:storagesense").
    Page(&'static str),
    /// A program Windows ships in System32, by name, with its arguments.
    Program(&'static str, String),
}

impl Launch {
    /// Disk Cleanup for one drive: `cleanmgr.exe /d C`.
    pub fn disk_cleanup(drive: &str) -> Launch {
        let letter = drive.trim_end_matches(['\\', ':']);
        Launch::Program(DISK_CLEANUP, format!("/d {letter}"))
    }
}

/// Opens it. Returns once Windows has started it (or the person said no to
/// the administrator prompt), not when it finishes.
pub fn launch(what: &Launch) -> Result<(), String> {
    let (file, args) = resolve(what)?;
    execute(None, &file, &args)
}

/// The file and arguments ShellExecuteW is given for `what`: Windows'
/// own programs by their full path.
pub fn resolve(what: &Launch) -> Result<(String, String), String> {
    Ok(match what {
        Launch::Command(command) => {
            let (program, args) = split_command(command);
            if program.is_empty() {
                return Err(crate::t!("shell.no_uninstaller").into());
            }
            (pinned(&program), args)
        }
        Launch::Page(uri) => (uri.to_string(), String::new()),
        Launch::Program(program, args) => (crate::sys::system_program(program).to_string_lossy().into_owned(), args.clone()),
    })
}

/// A bare program name in an uninstall command (`MsiExec.exe /X{…}`) is
/// taken from System32 when Windows ships it there, so a folder earlier on
/// the PATH cannot stand in for it. Anything else is left as listed.
fn pinned(program: &str) -> String {
    if program.contains(['\\', '/', ':']) {
        return program.to_string();
    }
    let shipped = crate::sys::system_program(program);
    if shipped.is_file() { shipped.to_string_lossy().into_owned() } else { program.to_string() }
}

/// Starts this program again as administrator, with the same arguments.
/// Windows asks the person first; saying no is an error.
pub fn restart_as_admin() -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let args: Vec<String> = std::env::args_os().skip(1).map(|a| quote_arg(&a.to_string_lossy())).collect();
    execute(Some("runas"), &exe.to_string_lossy(), &args.join(" "))
}

/// True when this process already runs as administrator: restarting it
/// that way would change nothing. Reads the token's elevation, which,
/// unlike the old IsUserAnAdmin, says the truth under UAC.
pub fn is_elevated() -> bool {
    crate::sys::is_elevated()
}

/// Splits a command line into the program and the rest:
/// `"C:\App\Update.exe" --uninstall`, `C:\Program Files\App\unins000.exe /S`,
/// `MsiExec.exe /X{...}`. A quoted program ends at its closing quote; an
/// unquoted one at the first ".exe" that ends a word, as installers write
/// paths with spaces and no quotes, or else at the first space.
pub fn split_command(command: &str) -> (String, String) {
    let command = command.trim();
    if let Some(rest) = command.strip_prefix('"') {
        return match rest.split_once('"') {
            Some((program, args)) => (program.to_string(), args.trim().to_string()),
            None => (rest.to_string(), String::new()),
        };
    }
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

/// One argument for a Windows command line: quoted when it has spaces or
/// quotes, with backslashes before a quote (and before the closing quote)
/// doubled, so the program reads it back unchanged: `C:\My Folder\`
/// becomes `"C:\My Folder\\"`, not `"C:\My Folder\"`, whose last quote
/// would be read as part of the argument.
pub fn quote_arg(arg: &str) -> String {
    if !arg.is_empty() && !arg.contains([' ', '\t', '"']) {
        return arg.into();
    }
    let mut out = String::from('"');
    let mut slashes = 0;
    for c in arg.chars() {
        match c {
            '\\' => slashes += 1,
            '"' => {
                out.extend(std::iter::repeat_n('\\', slashes * 2 + 1));
                slashes = 0;
            }
            _ => {
                out.extend(std::iter::repeat_n('\\', slashes));
                slashes = 0;
            }
        }
        if c != '\\' {
            out.push(c);
        }
    }
    out.extend(std::iter::repeat_n('\\', slashes * 2));
    out.push('"');
    out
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
    }
}

#[cfg(windows)]
fn execute(verb: Option<&str>, file: &str, args: &str) -> Result<(), String> {
    const SW_SHOWNORMAL: i32 = 1;
    if cfg!(test) {
        return Err("tests never start programs".into());
    }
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
        5 => Err(crate::t!("shell.denied").into()),
        2 | 3 => Err(crate::t!("shell.gone").into()),
        c => Err(crate::t!("shell.failed", code = c)),
    }
}

#[cfg(not(windows))]
fn execute(_verb: Option<&str>, _file: &str, _args: &str) -> Result<(), String> {
    Err(crate::t!("shell.only_windows").into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn splits_uninstall_commands_the_way_windows_lists_them() {
        let s = |a: &str, b: &str| (a.to_string(), b.to_string());
        assert_eq!(
            split_command(r#""C:\Users\mo\AppData\Local\Discord\Update.exe" --uninstall"#),
            s(r"C:\Users\mo\AppData\Local\Discord\Update.exe", "--uninstall")
        );
        assert_eq!(split_command(r#""C:\a\Update.exe" --uninstall -s"#), s(r"C:\a\Update.exe", "--uninstall -s"));
        assert_eq!(
            split_command(r"C:\Program Files\Some App\unins000.exe /SILENT"),
            s(r"C:\Program Files\Some App\unins000.exe", "/SILENT")
        );
        assert_eq!(
            split_command(r"C:\Program Files\Tool\Uninstall Tool.exe --remove"),
            s(r"C:\Program Files\Tool\Uninstall Tool.exe", "--remove")
        );
        assert_eq!(split_command(r"C:\Program Files\Some App\uninstall.exe"), s(r"C:\Program Files\Some App\uninstall.exe", ""));
        assert_eq!(split_command("MsiExec.exe /X{1234-5678}"), s("MsiExec.exe", "/X{1234-5678}"));
        assert_eq!(split_command(r#""C:\App\remove.exe""#), s(r"C:\App\remove.exe", ""));
        assert_eq!(split_command(r#""C:\App\no end quote"#), s(r"C:\App\no end quote", ""));
        // ".exe" inside a folder name is not the end of the program.
        assert_eq!(split_command(r"C:\Program Files\a.exes\run.exe -x"), s(r"C:\Program Files\a.exes\run.exe", "-x"));
        assert_eq!(split_command("rundll32 shell32.dll,Control_RunDLL"), s("rundll32", "shell32.dll,Control_RunDLL"));
        assert_eq!(split_command("  "), s("", ""));
    }

    #[test]
    fn quotes_arguments_so_they_read_back_unchanged() {
        assert_eq!(quote_arg("--demo"), "--demo");
        assert_eq!(quote_arg("--drive=D:"), "--drive=D:");
        assert_eq!(quote_arg("My Games"), "\"My Games\"");
        // A trailing backslash must not escape the closing quote.
        assert_eq!(quote_arg(r"C:\My Folder\"), r#""C:\My Folder\\""#);
        assert_eq!(quote_arg(r"C:\My Folder\\"), r#""C:\My Folder\\\\""#);
        assert_eq!(quote_arg(r#"say "hi""#), r#""say \"hi\"""#);
        assert_eq!(quote_arg(r#"a\"b c"#), r#""a\\\"b c""#);
        assert_eq!(quote_arg(r"C:\no\spaces\"), r"C:\no\spaces\", "unquoted: backslashes stay as they are");
        assert_eq!(quote_arg(""), "\"\"");
    }

    #[test]
    fn windows_programs_start_from_system32() {
        let system = crate::sys::system_dir();
        let (file, args) = resolve(&Launch::disk_cleanup("D:")).unwrap();
        assert_eq!((Path::new(&file), args.as_str()), (system.join("cleanmgr.exe").as_path(), "/d D"));
        assert_eq!(resolve(&Launch::disk_cleanup("C:\\")).unwrap().1, "/d C");
        assert_eq!(resolve(&Launch::Page(STORAGE_SENSE)).unwrap(), (STORAGE_SENSE.to_string(), String::new()));
        // A listed path is used as listed; a bare name Windows ships comes from System32.
        let own = resolve(&Launch::Command(r#""C:\App\uninst.exe" /S"#.into())).unwrap();
        assert_eq!(own, (r"C:\App\uninst.exe".to_string(), "/S".to_string()));
        #[cfg(windows)]
        {
            let msi = resolve(&Launch::Command("MsiExec.exe /X{1234}".into())).unwrap();
            assert_eq!(Path::new(&msi.0), system.join("MsiExec.exe"));
            assert_eq!(msi.1, "/X{1234}");
        }
        let unknown = resolve(&Launch::Command("not-a-windows-program-xyz.exe /x".into())).unwrap();
        assert_eq!(unknown.0, "not-a-windows-program-xyz.exe");
        assert!(resolve(&Launch::Command("  ".into())).is_err());
    }

    #[test]
    fn tests_start_nothing() {
        assert!(launch(&Launch::Page(APPS_SETTINGS)).is_err());
        assert!(launch(&Launch::Command("notepad.exe".into())).is_err());
        assert!(restart_as_admin().is_err());
        // Reading whether this process is elevated is harmless.
        let _ = is_elevated();
    }
}
