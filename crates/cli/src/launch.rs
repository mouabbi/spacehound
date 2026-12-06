//! Starting other programs through the Windows shell: an app's own
//! uninstaller, Settings › Apps, Storage Sense, Disk Cleanup, and
//! spacehound itself as administrator.
//! The shell, unlike starting a process directly, shows the administrator
//! prompt an uninstaller asks for. Tests never start anything.

/// Opens Settings › Apps › Installed apps.
pub const APPS_SETTINGS: &str = "ms-settings:appsfeatures";
/// Opens Settings › System › Storage, where Storage Sense and its cleanup are.
pub const STORAGE_SENSE: &str = "ms-settings:storagesense";

/// Opens a document or a link (`ms-settings:appsfeatures`) the way a double-click does.
pub fn open(target: &str) -> Result<(), String> {
    shell("open", target, "")
}

/// Runs an UninstallString as Windows lists it: `"C:\…\uninst.exe" /x`,
/// `MsiExec.exe /X{…}`, or a path with spaces and no quotes.
pub fn run_command(command: &str) -> Result<(), String> {
    let (program, args) = split_command(command);
    if program.is_empty() {
        return Err("the app lists no uninstaller".into());
    }
    shell("open", &program, &args)
}

/// Starts this program again as administrator, with the same arguments.
/// Windows asks first; saying no is an error.
pub fn restart_as_admin() -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let args: Vec<String> = std::env::args_os().skip(1).map(|a| quote_arg(&a.to_string_lossy())).collect();
    shell("runas", &exe.to_string_lossy(), &args.join(" "))
}

/// The program and its arguments in a command line. A quoted program ends at
/// its closing quote; an unquoted one at ".exe", as installers write paths
/// with spaces and no quotes, or else at the first space.
pub fn split_command(command: &str) -> (String, String) {
    let command = command.trim();
    if let Some(rest) = command.strip_prefix('"') {
        return match rest.split_once('"') {
            Some((program, args)) => (program.to_string(), args.trim().to_string()),
            None => (rest.to_string(), String::new()),
        };
    }
    let lower = command.to_ascii_lowercase();
    let end = match lower.find(".exe") {
        Some(at) if lower[at + 4..].is_empty() || lower[at + 4..].starts_with(' ') => at + 4,
        _ => command.find(' ').unwrap_or(command.len()),
    };
    (command[..end].to_string(), command[end..].trim().to_string())
}

/// One argument for a Windows command line: quoted when it has spaces or
/// quotes, with backslashes before a quote doubled, so the program reads it
/// back unchanged.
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

/// True when this process already runs as administrator: restarting it
/// that way would change nothing.
pub fn is_elevated() -> bool {
    #[cfg(windows)]
    {
        let mut token = std::ptr::null_mut();
        // SAFETY: GetCurrentProcess returns a pseudo handle that needs no closing; `token` receives a handle we close below.
        if unsafe { ffi::OpenProcessToken(ffi::GetCurrentProcess(), ffi::TOKEN_QUERY, &mut token) } == 0 {
            return false;
        }
        let mut elevated = 0u32;
        let mut written = 0u32;
        // SAFETY: TokenElevation fills one DWORD; the buffer is that size and `token` is open for querying.
        let ok = unsafe { ffi::GetTokenInformation(token, ffi::TOKEN_ELEVATION, (&mut elevated as *mut u32).cast(), 4, &mut written) };
        // SAFETY: `token` was opened above and is closed once.
        unsafe { ffi::CloseHandle(token) };
        ok != 0 && elevated != 0
    }
    #[cfg(not(windows))]
    {
        false
    }
}

fn shell(verb: &str, file: &str, args: &str) -> Result<(), String> {
    if cfg!(test) {
        return Err("tests never start programs".into());
    }
    #[cfg(windows)]
    {
        let wide = |text: &str| text.encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
        let (verb, file, args) = (wide(verb), wide(file), wide(args));
        // SAFETY: every string is NUL-terminated and outlives the call; no window owns the prompt.
        let result = unsafe {
            ffi::ShellExecuteW(std::ptr::null_mut(), verb.as_ptr(), file.as_ptr(), args.as_ptr(), std::ptr::null(), ffi::SW_SHOWNORMAL)
        };
        // Above 32 is success; anything else is an error code.
        if result > 32 {
            return Ok(());
        }
        let error = std::io::Error::last_os_error();
        Err(if error.raw_os_error() == Some(ffi::ERROR_CANCELLED) {
            "Windows was not given permission".into()
        } else {
            error.to_string().trim().trim_end_matches('.').to_string()
        })
    }
    #[cfg(not(windows))]
    {
        let _ = (verb, file, args);
        Err("only on Windows".into())
    }
}

#[cfg(windows)]
mod ffi {
    use std::ffi::c_void;

    pub const SW_SHOWNORMAL: i32 = 1;
    pub const TOKEN_QUERY: u32 = 0x0008;
    /// TOKEN_INFORMATION_CLASS::TokenElevation.
    pub const TOKEN_ELEVATION: u32 = 20;
    pub const ERROR_CANCELLED: i32 = 1223;

    #[link(name = "shell32")]
    unsafe extern "system" {
        pub fn ShellExecuteW(
            window: *mut c_void,
            verb: *const u16,
            file: *const u16,
            parameters: *const u16,
            directory: *const u16,
            show: i32,
        ) -> isize;
    }

    #[link(name = "advapi32")]
    unsafe extern "system" {
        pub fn OpenProcessToken(process: *mut c_void, access: u32, token: *mut *mut c_void) -> i32;
        pub fn GetTokenInformation(token: *mut c_void, class: u32, info: *mut c_void, length: u32, written: *mut u32) -> i32;
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        pub fn GetCurrentProcess() -> *mut c_void;
        pub fn CloseHandle(handle: *mut c_void) -> i32;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_uninstall_commands() {
        let split = |c: &str| {
            let (p, a) = split_command(c);
            (p, a)
        };
        let pair = |p: &str, a: &str| (p.to_string(), a.to_string());
        assert_eq!(
            split(r#""C:\Users\mo\AppData\Local\CapCut\Apps\uninst.exe" /S"#),
            pair(r"C:\Users\mo\AppData\Local\CapCut\Apps\uninst.exe", "/S")
        );
        assert_eq!(split("MsiExec.exe /X{1234}"), pair("MsiExec.exe", "/X{1234}"));
        assert_eq!(
            split(r"C:\Program Files\Tool\Uninstall Tool.exe --remove"),
            pair(r"C:\Program Files\Tool\Uninstall Tool.exe", "--remove")
        );
        assert_eq!(split(r"C:\Program Files\Tool\unins000.exe"), pair(r"C:\Program Files\Tool\unins000.exe", ""));
        assert_eq!(split(r#""C:\a\Update.exe" --uninstall -s"#), pair(r"C:\a\Update.exe", "--uninstall -s"));
        assert_eq!(split("rundll32 shell32.dll,Control_RunDLL"), pair("rundll32", "shell32.dll,Control_RunDLL"));
        assert_eq!(split("  "), pair("", ""));
    }

    #[test]
    fn quotes_arguments_only_when_needed() {
        assert_eq!(quote_arg("--demo"), "--demo");
        assert_eq!(quote_arg("--drive=D:"), "--drive=D:");
        assert_eq!(quote_arg("My Games"), "\"My Games\"");
        assert_eq!(quote_arg(r"C:\My Folder\"), r#""C:\My Folder\\""#);
        assert_eq!(quote_arg(r#"say "hi""#), r#""say \"hi\"""#);
        assert_eq!(quote_arg(""), "\"\"");
    }

    #[test]
    fn tests_start_nothing() {
        assert!(open(APPS_SETTINGS).is_err());
        assert!(run_command("notepad.exe").is_err());
        assert!(restart_as_admin().is_err());
        // Reading whether this process is elevated is harmless.
        let _ = is_elevated();
    }
}
