//! The few Windows calls spacehound needs, declared by hand so there is no
//! dependency on a large bindings crate. On other systems they return
//! nothing, which keeps the demo and the tests building everywhere.

use std::fs::Metadata;

/// FILE_ATTRIBUTE_REPARSE_POINT: junctions and symbolic links. Never followed.
pub const ATTR_REPARSE_POINT: u32 = 0x400;
/// Placeholders of cloud files (OneDrive "online-only"): listed, but not on disk.
const ATTR_OFFLINE: u32 = 0x1000;
const ATTR_RECALL_ON_OPEN: u32 = 0x40000;
const ATTR_RECALL_ON_DATA_ACCESS: u32 = 0x400000;

/// The attributes of a file, from the directory listing (no file is opened).
pub fn attributes(md: &Metadata) -> u32 {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        md.file_attributes()
    }
    #[cfg(not(windows))]
    {
        let _ = md;
        0
    }
}

/// True for junctions and links: they point at data counted somewhere else.
pub fn is_link(md: &Metadata) -> bool {
    md.file_type().is_symlink() || attributes(md) & ATTR_REPARSE_POINT != 0
}

/// True when the path itself is a junction, symbolic link or any other
/// reparse point, looked at without following it: the same test as
/// [`is_link`]. False when it cannot be read; code that is about to remove
/// something checks with `browse::via_link`, which refuses then instead.
pub fn is_link_path(path: &std::path::Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|md| is_link(&md))
}

/// Bytes a file takes on this disk. Online-only cloud files take none.
pub fn file_bytes(md: &Metadata) -> u64 {
    bytes_of(attributes(md), md.len())
}

/// [`file_bytes`] from a file's attributes and length.
fn bytes_of(attributes: u32, len: u64) -> u64 {
    if attributes & (ATTR_OFFLINE | ATTR_RECALL_ON_OPEN | ATTR_RECALL_ON_DATA_ACCESS) != 0 {
        return 0;
    }
    len
}

// ---- listing a folder -----------------------------------------------------------

const ATTR_DIRECTORY: u32 = 0x10;
/// 100 ns steps from 1601, where Windows counts time from, to 1970.
const FILETIME_1970: u64 = 116_444_736_000_000_000;

/// One thing in a folder, as the folder's listing describes it: name,
/// attributes, size and last write time all come with the listing, so no
/// file is opened. Gives the same answers as [`is_link`], [`file_bytes`]
/// and `scan::modified_ms` on the entry's `fs::Metadata`.
pub struct Entry<'a> {
    /// The name as Windows stores it, which may not be valid Unicode.
    pub name: &'a [u16],
    pub attributes: u32,
    /// Length in bytes.
    pub len: u64,
    /// Last write time: 100 ns steps since 1601.
    pub written: u64,
}

impl Entry<'_> {
    pub fn is_dir(&self) -> bool {
        self.attributes & ATTR_DIRECTORY != 0
    }

    /// True for junctions, links and every other reparse point: never followed.
    pub fn is_link(&self) -> bool {
        self.attributes & ATTR_REPARSE_POINT != 0
    }

    /// Bytes it takes on this disk, as [`file_bytes`] counts them.
    pub fn bytes(&self) -> u64 {
        bytes_of(self.attributes, self.len)
    }

    /// When it was last modified, in milliseconds since 1970. None before 1970.
    pub fn modified_ms(&self) -> Option<i64> {
        i64::try_from(self.written.checked_sub(FILETIME_1970)? / 10_000).ok()
    }

    /// Its path inside `folder`.
    pub fn path_in(&self, folder: &std::path::Path) -> std::path::PathBuf {
        #[cfg(windows)]
        {
            use std::os::windows::ffi::OsStringExt;
            folder.join(std::ffi::OsString::from_wide(self.name))
        }
        #[cfg(not(windows))]
        {
            folder.join(String::from_utf16_lossy(self.name))
        }
    }
}

#[cfg(windows)]
mod find {
    /// WIN32_FIND_DATAW.
    #[repr(C)]
    pub struct FindData {
        pub attributes: u32,
        pub created: [u32; 2],
        pub accessed: [u32; 2],
        pub written: [u32; 2],
        pub size_high: u32,
        pub size_low: u32,
        pub reserved0: u32,
        pub reserved1: u32,
        pub name: [u16; 260],
        pub short_name: [u16; 14],
    }

    const _: () = assert!(std::mem::size_of::<FindData>() == 592);

    /// FindExInfoBasic: no short 8.3 name, which Windows then need not look up.
    pub const INFO_BASIC: u32 = 1;
    /// FindExSearchNameMatch.
    pub const SEARCH_NAME_MATCH: u32 = 0;
    /// FIND_FIRST_EX_LARGE_FETCH: a bigger buffer per trip to the file system.
    pub const LARGE_FETCH: u32 = 2;
    pub const INVALID_HANDLE: isize = -1;
    pub const ERROR_FILE_NOT_FOUND: i32 = 2;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        pub fn FindFirstFileExW(
            name: *const u16,
            info_level: u32,
            data: *mut FindData,
            search_op: u32,
            filter: *mut std::ffi::c_void,
            flags: u32,
        ) -> isize;
        pub fn FindNextFileW(handle: isize, data: *mut FindData) -> i32;
        pub fn FindClose(handle: isize) -> i32;
    }

    /// Closes a search when dropped, even when the caller panics.
    pub struct Search(pub isize);

    impl Drop for Search {
        fn drop(&mut self) {
            // SAFETY: the handle came from FindFirstFileExW and is closed once.
            unsafe { FindClose(self.0) };
        }
    }
}

/// The UTF-16 pattern that lists everything in a folder: `folder\*`, in the
/// `\\?\` form when the path is too long for the plain one, as Rust's own
/// `fs::read_dir` does.
#[cfg(windows)]
fn search_pattern(folder: &std::path::Path) -> std::io::Result<Vec<u16>> {
    use std::os::windows::ffi::OsStrExt;
    let mut wide: Vec<u16> = folder.as_os_str().encode_wide().collect();
    let verbatim = |w: &[u16]| w.starts_with(&[b'\\' as u16, b'\\' as u16, b'?' as u16, b'\\' as u16]);
    // Room for `\*` and the nul within MAX_PATH, as Windows counts it for folders.
    if wide.len() > 247 && !verbatim(&wide) {
        let full = std::path::absolute(folder)?;
        let full: Vec<u16> = full.as_os_str().encode_wide().collect();
        let unc = full.starts_with(&[b'\\' as u16, b'\\' as u16]);
        let prefix: &str = if verbatim(&full) {
            ""
        } else if unc {
            r"\\?\UNC"
        } else {
            r"\\?\"
        };
        let rest = if unc && !verbatim(&full) { &full[1..] } else { &full[..] };
        wide = prefix.encode_utf16().chain(rest.iter().copied()).collect();
    }
    if wide.last().is_some_and(|&c| c != b'\\' as u16 && c != b'/' as u16) {
        wide.push(b'\\' as u16);
    }
    wide.extend([b'*' as u16, 0]);
    Ok(wide)
}

/// Lists a folder, calling `each` for everything in it but `.` and `..`.
/// Uses FindFirstFileExW with the basic information and the large buffer,
/// which is quicker than `fs::read_dir` and copies nothing it does not need:
/// a scan lists millions of entries and only makes paths for folders.
/// Errors only when the folder cannot be opened; PermissionDenied when this
/// account may not read it.
pub fn list_dir(folder: &std::path::Path, mut each: impl FnMut(&Entry)) -> std::io::Result<()> {
    #[cfg(windows)]
    {
        let pattern = search_pattern(folder)?;
        // SAFETY: zeroed is a valid FindData (plain integers and arrays).
        let mut data: find::FindData = unsafe { std::mem::zeroed() };
        // SAFETY: `pattern` is nul-terminated; `data` is a valid FindData; the filter must be null.
        let handle = unsafe {
            find::FindFirstFileExW(
                pattern.as_ptr(),
                find::INFO_BASIC,
                &mut data,
                find::SEARCH_NAME_MATCH,
                std::ptr::null_mut(),
                find::LARGE_FETCH,
            )
        };
        if handle == find::INVALID_HANDLE {
            let error = std::io::Error::last_os_error();
            // A drive root with nothing in it has no `.` to find.
            return if error.raw_os_error() == Some(find::ERROR_FILE_NOT_FOUND) { Ok(()) } else { Err(error) };
        }
        let search = find::Search(handle);
        loop {
            let len = data.name.iter().position(|&c| c == 0).unwrap_or(data.name.len());
            let name = &data.name[..len];
            let dots = name == [b'.' as u16] || name == [b'.' as u16, b'.' as u16];
            if !dots {
                each(&Entry {
                    name,
                    attributes: data.attributes,
                    len: (u64::from(data.size_high) << 32) | u64::from(data.size_low),
                    written: (u64::from(data.written[1]) << 32) | u64::from(data.written[0]),
                });
            }
            // SAFETY: the search is open; `data` is a valid FindData.
            if unsafe { find::FindNextFileW(search.0, &mut data) } == 0 {
                // ERROR_NO_MORE_FILES at the end; any other error ends the listing too.
                return Ok(());
            }
        }
    }
    #[cfg(not(windows))]
    {
        for entry in std::fs::read_dir(folder)?.flatten() {
            let Ok(md) = std::fs::symlink_metadata(entry.path()) else { continue };
            let name: Vec<u16> = entry.file_name().to_string_lossy().encode_utf16().collect();
            let written = md
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |d| FILETIME_1970 + (d.as_nanos() / 100) as u64);
            let attributes = if md.is_dir() { ATTR_DIRECTORY } else { 0 } | if md.is_symlink() { ATTR_REPARSE_POINT } else { 0 };
            each(&Entry { name: &name, attributes, len: md.len(), written });
        }
        Ok(())
    }
}

#[cfg(windows)]
mod ffi {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        pub fn GetLogicalDrives() -> u32;
        pub fn GetDriveTypeW(root: *const u16) -> u32;
        pub fn GetVolumeInformationW(
            root: *const u16,
            name: *mut u16,
            name_len: u32,
            serial: *mut u32,
            max_component: *mut u32,
            flags: *mut u32,
            fs_name: *mut u16,
            fs_name_len: u32,
        ) -> i32;
        pub fn GetDiskFreeSpaceExW(directory: *const u16, free_to_caller: *mut u64, total: *mut u64, total_free: *mut u64) -> i32;
        pub fn GetUserDefaultUILanguage() -> u16;
    }
}

#[cfg(windows)]
mod shell {
    use std::ffi::c_void;

    /// SHFILEOPSTRUCTW: naturally aligned on 64-bit Windows, packed to one
    /// byte on 32-bit Windows (shellapi.h uses pshpack1 there). Read its
    /// fields by value only: a packed field may not be borrowed.
    #[cfg_attr(target_pointer_width = "64", repr(C))]
    #[cfg_attr(target_pointer_width = "32", repr(C, packed(1)))]
    pub struct FileOp {
        pub hwnd: *mut c_void,
        pub func: u32,
        pub from: *const u16,
        pub to: *const u16,
        pub flags: u16,
        pub aborted: i32,
        pub mappings: *mut c_void,
        pub title: *const u16,
    }

    #[cfg(target_pointer_width = "64")]
    const _: () = assert!(std::mem::size_of::<FileOp>() == 56);
    #[cfg(target_pointer_width = "32")]
    const _: () = assert!(std::mem::size_of::<FileOp>() == 30);

    #[link(name = "shell32")]
    unsafe extern "system" {
        pub fn SHFileOperationW(op: *mut FileOp) -> i32;
    }
}

/// Moves a file or folder to the Recycle Bin, the way Explorer's Delete does,
/// so it can be restored. If Windows would have to delete it for good (too big
/// for the bin, or a drive without one), it asks first instead of doing it silently.
pub fn recycle(path: &std::path::Path) -> Result<(), String> {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        const FO_DELETE: u32 = 3;
        const FOF_SILENT: u16 = 0x4;
        const FOF_NOCONFIRMATION: u16 = 0x10;
        const FOF_ALLOWUNDO: u16 = 0x40;
        const FOF_NOERRORUI: u16 = 0x400;
        const FOF_WANTNUKEWARNING: u16 = 0x4000;
        let absolute = std::path::absolute(path).map_err(|e| e.to_string())?;
        // SHFileOperationW takes only plain paths shorter than MAX_PATH, and
        // the Recycle Bin cannot hold longer ones either: say so instead of
        // passing on an error code nobody can read.
        let plain = recycle_path(&absolute).ok_or_else(|| crate::t!("error.too_long").to_string())?;
        // A list of paths, each nul-terminated, ending with an extra nul.
        let from: Vec<u16> = plain.encode_wide().chain([0, 0]).collect();
        let mut op = shell::FileOp {
            hwnd: std::ptr::null_mut(),
            func: FO_DELETE,
            from: from.as_ptr(),
            to: std::ptr::null(),
            flags: FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_SILENT | FOF_NOERRORUI | FOF_WANTNUKEWARNING,
            aborted: 0,
            mappings: std::ptr::null_mut(),
            title: std::ptr::null(),
        };
        // SAFETY: `from` is double-nul terminated and outlives the call; other pointers are null as allowed.
        let code = unsafe { shell::SHFileOperationW(&mut op) };
        // DE_PATHTOODEEP and DE_FILENAMETOOLONG: something inside is too deep for the bin.
        if code == 0x79 || code == 0x81 {
            return Err(crate::t!("error.too_long").into());
        }
        if code != 0 {
            return Err(crate::t!("error.recycle_refused", code = format!("{code:#x}")));
        }
        let aborted = op.aborted;
        if aborted != 0 {
            return Err(crate::t!("error.cancelled").into());
        }
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        Err(crate::t!("error.no_recycle_bin").into())
    }
}

/// The path as SHFileOperationW takes it: without the `\\?\` prefix and
/// shorter than MAX_PATH (260 characters with the closing nul). None when it
/// is too long, or a verbatim form with no plain spelling.
pub fn recycle_path(absolute: &std::path::Path) -> Option<std::ffi::OsString> {
    const MAX_PATH: usize = 260;
    let text = absolute.as_os_str().to_str().map(str::to_owned);
    let plain: std::ffi::OsString = match text.as_deref() {
        Some(t) if t.starts_with(r"\\?\UNC\") => format!(r"\\{}", &t[8..]).into(),
        Some(t) if t.starts_with(r"\\?\") => {
            let rest = &t[4..];
            // Only `\\?\C:\...` has a plain spelling; `\\?\Volume{...}` and the like do not.
            let disk = rest.as_bytes().get(1) == Some(&b':') && rest.as_bytes()[0].is_ascii_alphabetic();
            if !disk {
                return None;
            }
            rest.into()
        }
        _ => absolute.as_os_str().to_owned(),
    };
    #[cfg(windows)]
    let len = {
        use std::os::windows::ffi::OsStrExt;
        plain.encode_wide().count()
    };
    #[cfg(not(windows))]
    let len = plain.len();
    (len < MAX_PATH).then_some(plain)
}

// ---- this account and the Windows folders ---------------------------------------

#[cfg(windows)]
mod token {
    use std::ffi::c_void;

    pub const TOKEN_QUERY: u32 = 0x0008;
    /// TOKEN_INFORMATION_CLASS::TokenUser.
    pub const TOKEN_USER: u32 = 1;
    /// TOKEN_INFORMATION_CLASS::TokenElevation.
    pub const TOKEN_ELEVATION: u32 = 20;

    #[link(name = "advapi32")]
    unsafe extern "system" {
        pub fn OpenProcessToken(process: *mut c_void, access: u32, token: *mut *mut c_void) -> i32;
        pub fn GetTokenInformation(token: *mut c_void, class: u32, info: *mut c_void, length: u32, written: *mut u32) -> i32;
        pub fn ConvertSidToStringSidW(sid: *mut c_void, text: *mut *mut u16) -> i32;
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        pub fn GetCurrentProcess() -> *mut c_void;
        pub fn CloseHandle(handle: *mut c_void) -> i32;
        pub fn LocalFree(memory: *mut c_void) -> *mut c_void;
        pub fn GetSystemDirectoryW(buffer: *mut u16, size: u32) -> u32;
        pub fn GetWindowsDirectoryW(buffer: *mut u16, size: u32) -> u32;
    }

    /// This process's access token, closed when dropped.
    pub struct Token(pub *mut c_void);

    impl Token {
        pub fn open() -> Option<Token> {
            let mut handle = std::ptr::null_mut();
            // SAFETY: GetCurrentProcess returns a pseudo handle that needs no closing; `handle` receives a token closed on drop.
            let ok = unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut handle) };
            (ok != 0 && !handle.is_null()).then_some(Token(handle))
        }

        /// One kind of information about the token, in a buffer aligned for
        /// the structure Windows writes. Pointers in that structure point into
        /// the buffer itself, so read them while it is alive.
        pub fn information(&self, class: u32) -> Option<Vec<u64>> {
            let mut needed = 0u32;
            // SAFETY: asking for the size only: a null buffer of length 0 is allowed.
            unsafe { GetTokenInformation(self.0, class, std::ptr::null_mut(), 0, &mut needed) };
            if needed == 0 {
                return None;
            }
            let mut buffer = vec![0u64; (needed as usize).div_ceil(8)];
            // SAFETY: `buffer` holds at least `needed` bytes; the token is open for querying.
            let ok = unsafe { GetTokenInformation(self.0, class, buffer.as_mut_ptr().cast(), needed, &mut needed) };
            (ok != 0).then_some(buffer)
        }
    }

    impl Drop for Token {
        fn drop(&mut self) {
            // SAFETY: the handle came from OpenProcessToken and is closed once.
            unsafe { CloseHandle(self.0) };
        }
    }
}

/// This account's SID as text, e.g. "S-1-5-21-…-1001", read from the
/// process's own token: no program is started to ask. None off Windows.
pub fn user_sid() -> Option<String> {
    #[cfg(windows)]
    {
        let token = token::Token::open()?;
        let user = token.information(token::TOKEN_USER)?;
        // TOKEN_USER starts with a SID_AND_ATTRIBUTES whose first field points at the SID, inside `user`.
        // SAFETY: the buffer is 8-byte aligned and at least one pointer long, as Windows filled a TOKEN_USER into it.
        let sid = unsafe { *user.as_ptr().cast::<*mut std::ffi::c_void>() };
        if sid.is_null() {
            return None;
        }
        let mut text: *mut u16 = std::ptr::null_mut();
        // SAFETY: `sid` points into `user`, which lives (unmoved) through the call; Windows allocates `text`, freed below.
        let ok = unsafe { token::ConvertSidToStringSidW(sid, &mut text) };
        drop(user);
        if ok == 0 || text.is_null() {
            return None;
        }
        let mut len = 0;
        // SAFETY: on success `text` is a nul-terminated UTF-16 string.
        while unsafe { *text.add(len) } != 0 {
            len += 1;
        }
        // SAFETY: the `len` characters before the nul were just read.
        let sid = String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(text, len) });
        // SAFETY: allocated by ConvertSidToStringSidW with LocalAlloc; freed once.
        unsafe { token::LocalFree(text.cast()) };
        sid.starts_with("S-1-").then_some(sid)
    }
    #[cfg(not(windows))]
    {
        None
    }
}

/// True when this process runs as administrator (an elevated token), so
/// restarting it that way would change nothing.
pub fn is_elevated() -> bool {
    #[cfg(windows)]
    {
        let Some(token) = token::Token::open() else { return false };
        // TOKEN_ELEVATION: one DWORD, non-zero when elevated.
        token.information(token::TOKEN_ELEVATION).is_some_and(|b| b.first().is_some_and(|&v| v as u32 != 0))
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// The Windows folder (`C:\Windows`), asked of Windows rather than read
/// from %SystemRoot%, which any program started from a tampered environment
/// could point elsewhere.
pub fn windows_dir() -> std::path::PathBuf {
    #[cfg(windows)]
    if let Some(dir) = system_folder(token::GetWindowsDirectoryW) {
        return dir;
    }
    std::path::PathBuf::from(format!("{}:\\Windows", crate::drives::system_letter()))
}

/// `C:\Windows\System32`, asked of Windows the same way.
pub fn system_dir() -> std::path::PathBuf {
    #[cfg(windows)]
    if let Some(dir) = system_folder(token::GetSystemDirectoryW) {
        return dir;
    }
    windows_dir().join("System32")
}

/// A program Windows ships, by its full path in System32 (`cleanmgr.exe` →
/// `C:\Windows\System32\cleanmgr.exe`), so no folder earlier on the PATH
/// can stand in for it.
pub fn system_program(name: &str) -> std::path::PathBuf {
    system_dir().join(name)
}

#[cfg(windows)]
fn system_folder(get: unsafe extern "system" fn(*mut u16, u32) -> u32) -> Option<std::path::PathBuf> {
    let mut buffer = [0u16; 261];
    // SAFETY: `buffer` holds as many characters as passed; the result is the length written.
    let len = unsafe { get(buffer.as_mut_ptr(), buffer.len() as u32) } as usize;
    (len > 0 && len < buffer.len()).then(|| std::path::PathBuf::from(String::from_utf16_lossy(&buffer[..len])))
}

#[cfg(windows)]
fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(windows)]
fn from_wide(buffer: &[u16]) -> String {
    let end = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
    String::from_utf16_lossy(&buffer[..end])
}

/// Drive letters in use, A to Z.
pub fn logical_drives() -> Vec<char> {
    #[cfg(windows)]
    {
        // SAFETY: no arguments; returns a bit mask.
        let mask = unsafe { ffi::GetLogicalDrives() };
        (0..26u8).filter(|i| mask & (1 << i) != 0).map(|i| (b'A' + i) as char).collect()
    }
    #[cfg(not(windows))]
    {
        Vec::new()
    }
}

/// The language Windows shows its own menus in, as a LANGID (0x040C is
/// French in France), or None off Windows.
pub fn ui_language() -> Option<u16> {
    #[cfg(windows)]
    {
        // SAFETY: no arguments; returns a number.
        Some(unsafe { ffi::GetUserDefaultUILanguage() })
    }
    #[cfg(not(windows))]
    {
        None
    }
}

/// What kind of drive a root like `C:\` is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DriveType {
    Removable,
    Fixed,
    Other,
}

pub fn drive_type(root: &str) -> DriveType {
    #[cfg(windows)]
    {
        let root = wide(root);
        // SAFETY: root is a nul-terminated UTF-16 string that outlives the call.
        match unsafe { ffi::GetDriveTypeW(root.as_ptr()) } {
            2 => DriveType::Removable,
            3 => DriveType::Fixed,
            _ => DriveType::Other,
        }
    }
    #[cfg(not(windows))]
    {
        let _ = root;
        DriveType::Other
    }
}

pub struct VolumeInfo {
    pub label: String,
    pub fstype: String,
    pub read_only: bool,
}

pub fn volume_info(root: &str) -> Option<VolumeInfo> {
    #[cfg(windows)]
    {
        const FILE_READ_ONLY_VOLUME: u32 = 0x80000;
        let root = wide(root);
        let mut name = [0u16; 261];
        let mut fs = [0u16; 261];
        let mut flags = 0u32;
        // SAFETY: buffers are as long as the lengths passed; null pointers are allowed for unused outputs.
        let ok = unsafe {
            ffi::GetVolumeInformationW(
                root.as_ptr(),
                name.as_mut_ptr(),
                name.len() as u32,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                &mut flags,
                fs.as_mut_ptr(),
                fs.len() as u32,
            )
        };
        if ok == 0 {
            return None;
        }
        Some(VolumeInfo { label: from_wide(&name), fstype: from_wide(&fs), read_only: flags & FILE_READ_ONLY_VOLUME != 0 })
    }
    #[cfg(not(windows))]
    {
        let _ = root;
        None
    }
}

/// The serial number Windows gave the volume at `root` ("C:\") when it was
/// formatted: it stays with the drive when its letter changes. None when
/// the volume cannot be read.
pub fn volume_serial(root: &str) -> Option<u32> {
    #[cfg(windows)]
    {
        let root = wide(root);
        let mut serial = 0u32;
        let null = std::ptr::null_mut();
        // SAFETY: root is nul-terminated; `serial` is a valid u32; the other outputs are null with zero lengths.
        let ok = unsafe { ffi::GetVolumeInformationW(root.as_ptr(), null, 0, &mut serial, null as _, null as _, null, 0) };
        (ok != 0).then_some(serial)
    }
    #[cfg(not(windows))]
    {
        let _ = root;
        None
    }
}

/// Capacity, bytes this account may still use, and bytes free in all.
pub fn disk_space(root: &str) -> Option<(u64, u64, u64)> {
    #[cfg(windows)]
    {
        let root = wide(root);
        let (mut available, mut total, mut free) = (0u64, 0u64, 0u64);
        // SAFETY: root is nul-terminated; the outputs are valid u64s.
        let ok = unsafe { ffi::GetDiskFreeSpaceExW(root.as_ptr(), &mut available, &mut total, &mut free) };
        if ok == 0 { None } else { Some((total, available, free)) }
    }
    #[cfg(not(windows))]
    {
        let _ = root;
        None
    }
}

// ---- the registry (read only) ---------------------------------------------------

#[cfg(windows)]
mod reg {
    use std::ffi::c_void;

    /// HKEY: a handle the size of a pointer. Declared as an integer so the
    /// predefined keys, which are small negative numbers, can be constants.
    pub type Hkey = isize;
    pub const HKEY_CURRENT_USER: Hkey = 0x8000_0001u32 as i32 as isize;
    pub const HKEY_LOCAL_MACHINE: Hkey = 0x8000_0002u32 as i32 as isize;
    /// KEY_READ, and the 64-bit view of the registry even from a 32-bit build.
    pub const KEY_READ_64: u32 = 0x20019 | 0x0100;
    pub const RRF_RT_REG_SZ: u32 = 0x2;
    pub const RRF_RT_REG_DWORD: u32 = 0x10;
    pub const ERROR_SUCCESS: i32 = 0;
    pub const ERROR_MORE_DATA: i32 = 234;

    #[link(name = "advapi32")]
    unsafe extern "system" {
        pub fn RegOpenKeyExW(key: Hkey, sub_key: *const u16, options: u32, sam: u32, result: *mut Hkey) -> i32;
        pub fn RegCloseKey(key: Hkey) -> i32;
        pub fn RegEnumKeyExW(
            key: Hkey,
            index: u32,
            name: *mut u16,
            name_len: *mut u32,
            reserved: *mut u32,
            class: *mut u16,
            class_len: *mut u32,
            last_write: *mut u64,
        ) -> i32;
        pub fn RegEnumValueW(
            key: Hkey,
            index: u32,
            name: *mut u16,
            name_len: *mut u32,
            reserved: *mut u32,
            kind: *mut u32,
            data: *mut u8,
            data_len: *mut u32,
        ) -> i32;
        pub fn RegGetValueW(
            key: Hkey,
            sub_key: *const u16,
            value: *const u16,
            flags: u32,
            kind: *mut u32,
            data: *mut c_void,
            data_len: *mut u32,
        ) -> i32;
    }

    #[repr(C)]
    pub struct Guid {
        pub data1: u32,
        pub data2: u16,
        pub data3: u16,
        pub data4: [u8; 8],
    }

    #[link(name = "shell32")]
    unsafe extern "system" {
        pub fn SHGetKnownFolderPath(id: *const Guid, flags: u32, token: isize, path: *mut *mut u16) -> i32;
    }

    #[link(name = "ole32")]
    unsafe extern "system" {
        pub fn CoTaskMemFree(memory: *mut c_void);
    }
}

/// The two parts of the registry spacehound reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hive {
    CurrentUser,
    LocalMachine,
}

/// A registry key opened for reading, closed when dropped. On other systems
/// nothing opens.
pub struct RegKey {
    #[cfg(windows)]
    handle: reg::Hkey,
}

impl RegKey {
    /// Opens `path` under a hive, in the 64-bit view. None when it is missing
    /// or this account may not read it.
    pub fn open(hive: Hive, path: &str) -> Option<RegKey> {
        #[cfg(windows)]
        {
            let root = match hive {
                Hive::CurrentUser => reg::HKEY_CURRENT_USER,
                Hive::LocalMachine => reg::HKEY_LOCAL_MACHINE,
            };
            open_under(root, path)
        }
        #[cfg(not(windows))]
        {
            let _ = (hive, path);
            None
        }
    }

    /// Opens a key inside this one.
    pub fn open_in(&self, path: &str) -> Option<RegKey> {
        #[cfg(windows)]
        {
            open_under(self.handle, path)
        }
        #[cfg(not(windows))]
        {
            let _ = path;
            None
        }
    }

    /// The names of the keys directly inside this one.
    pub fn subkeys(&self) -> Vec<String> {
        let mut names = Vec::new();
        #[cfg(windows)]
        for index in 0.. {
            // Key names are at most 255 characters.
            let mut name = [0u16; 256];
            let mut len = name.len() as u32;
            let null = std::ptr::null_mut();
            // SAFETY: `name` holds `len` characters; the optional outputs are null.
            let code = unsafe { reg::RegEnumKeyExW(self.handle, index, name.as_mut_ptr(), &mut len, null, null as _, null, null as _) };
            match code {
                reg::ERROR_SUCCESS => names.push(String::from_utf16_lossy(&name[..(len as usize).min(name.len())])),
                reg::ERROR_MORE_DATA => continue,
                _ => break,
            }
        }
        names
    }

    /// A text value, with %variables% expanded. None when missing or not text.
    pub fn string(&self, value: &str) -> Option<String> {
        #[cfg(windows)]
        {
            let value = wide(value);
            let mut buffer = vec![0u16; 512];
            for _ in 0..4 {
                let mut bytes = (buffer.len() * 2) as u32;
                // SAFETY: `buffer` holds `bytes` bytes; `value` is nul-terminated.
                let code = unsafe {
                    reg::RegGetValueW(
                        self.handle,
                        std::ptr::null(),
                        value.as_ptr(),
                        reg::RRF_RT_REG_SZ,
                        std::ptr::null_mut(),
                        buffer.as_mut_ptr().cast(),
                        &mut bytes,
                    )
                };
                match code {
                    reg::ERROR_SUCCESS => return Some(from_wide(&buffer[..(bytes as usize / 2).min(buffer.len())])),
                    reg::ERROR_MORE_DATA => buffer = vec![0u16; (bytes as usize / 2 + 1).max(buffer.len() * 2)],
                    _ => return None,
                }
            }
            None
        }
        #[cfg(not(windows))]
        {
            let _ = value;
            None
        }
    }

    /// A DWORD value. None when missing or of another type.
    pub fn dword(&self, value: &str) -> Option<u32> {
        #[cfg(windows)]
        {
            let value = wide(value);
            let mut data = 0u32;
            let mut bytes = 4u32;
            // SAFETY: `data` is 4 bytes, as `bytes` says; `value` is nul-terminated.
            let code = unsafe {
                reg::RegGetValueW(
                    self.handle,
                    std::ptr::null(),
                    value.as_ptr(),
                    reg::RRF_RT_REG_DWORD,
                    std::ptr::null_mut(),
                    (&mut data as *mut u32).cast(),
                    &mut bytes,
                )
            };
            (code == reg::ERROR_SUCCESS).then_some(data)
        }
        #[cfg(not(windows))]
        {
            let _ = value;
            None
        }
    }

    /// Every value in this key: its name and its raw data. Values too big
    /// for a few kilobytes are left out.
    pub fn values(&self) -> Vec<(String, Vec<u8>)> {
        let mut values = Vec::new();
        #[cfg(windows)]
        for index in 0.. {
            // Value names are at most 16383 characters.
            let mut name = vec![0u16; 16384];
            let mut name_len = name.len() as u32;
            let mut data = vec![0u8; 4096];
            let mut data_len = data.len() as u32;
            // SAFETY: both buffers hold as much as their lengths say; the optional outputs are null.
            let code = unsafe {
                reg::RegEnumValueW(
                    self.handle,
                    index,
                    name.as_mut_ptr(),
                    &mut name_len,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    data.as_mut_ptr(),
                    &mut data_len,
                )
            };
            match code {
                reg::ERROR_SUCCESS => {
                    data.truncate(data_len as usize);
                    values.push((String::from_utf16_lossy(&name[..(name_len as usize).min(name.len())]), data));
                }
                reg::ERROR_MORE_DATA => continue,
                _ => break,
            }
        }
        values
    }
}

#[cfg(windows)]
fn open_under(parent: reg::Hkey, path: &str) -> Option<RegKey> {
    let path = wide(path);
    let mut handle: reg::Hkey = 0;
    // SAFETY: `path` is nul-terminated; `handle` receives the key on success.
    let code = unsafe { reg::RegOpenKeyExW(parent, path.as_ptr(), 0, reg::KEY_READ_64, &mut handle) };
    (code == reg::ERROR_SUCCESS).then_some(RegKey { handle })
}

#[cfg(windows)]
impl Drop for RegKey {
    fn drop(&mut self) {
        // SAFETY: the handle came from RegOpenKeyExW and is closed once.
        unsafe { reg::RegCloseKey(self.handle) };
    }
}

/// False when Windows does not update last-access times on NTFS, which is
/// the default since Windows 10 1803 on most PCs: a file's access time then
/// says nothing about when it was opened. Read once.
pub fn access_times_updated() -> bool {
    static UPDATED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *UPDATED.get_or_init(|| {
        let value = RegKey::open(Hive::LocalMachine, r"SYSTEM\CurrentControlSet\Control\FileSystem")
            .and_then(|k| k.dword("NtfsDisableLastAccessUpdate"));
        access_updates_from(value)
    })
}

/// Reads NtfsDisableLastAccessUpdate: the low bit set means updates are off,
/// in both the plain forms (0, 1) and the "system managed" ones (0x80000002,
/// 0x80000003). Windows before 1803 has no value and keeps updating them.
pub fn access_updates_from(value: Option<u32>) -> bool {
    value.is_none_or(|v| v & 1 == 0)
}

/// The 16 bytes of a GUID written as `{6D809377-6AF0-444B-8957-A3773F02200E}`,
/// in the order Windows lays them out: three little-endian numbers, then eight bytes.
pub fn parse_guid(text: &str) -> Option<(u32, u16, u16, [u8; 8])> {
    let inner = text.strip_prefix('{')?.strip_suffix('}')?;
    let parts: Vec<&str> = inner.split('-').collect();
    let lens: Vec<usize> = parts.iter().map(|p| p.len()).collect();
    if lens != [8, 4, 4, 4, 12] || !inner.chars().all(|c| c == '-' || c.is_ascii_hexdigit()) {
        return None;
    }
    let tail = format!("{}{}", parts[3], parts[4]);
    let mut data4 = [0u8; 8];
    for (i, byte) in data4.iter_mut().enumerate() {
        *byte = u8::from_str_radix(tail.get(i * 2..i * 2 + 2)?, 16).ok()?;
    }
    Some((u32::from_str_radix(parts[0], 16).ok()?, u16::from_str_radix(parts[1], 16).ok()?, u16::from_str_radix(parts[2], 16).ok()?, data4))
}

/// Where a known folder (Program Files, AppData\Local, ...) is for this
/// account, from its GUID. None when Windows does not know it.
pub fn known_folder(guid: &str) -> Option<std::path::PathBuf> {
    #[cfg(windows)]
    {
        let (data1, data2, data3, data4) = parse_guid(guid)?;
        let id = reg::Guid { data1, data2, data3, data4 };
        let mut path: *mut u16 = std::ptr::null_mut();
        // SAFETY: `id` lives through the call; Windows allocates `path`, freed below whatever the result.
        let code = unsafe { reg::SHGetKnownFolderPath(&id, 0, 0, &mut path) };
        let found = if code == 0 && !path.is_null() {
            let mut len = 0;
            // SAFETY: on success `path` is a nul-terminated UTF-16 string.
            while unsafe { *path.add(len) } != 0 {
                len += 1;
            }
            // SAFETY: the `len` characters before the nul were just read.
            let text = String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(path, len) });
            Some(std::path::PathBuf::from(text))
        } else {
            None
        };
        // SAFETY: allocated by SHGetKnownFolderPath (or null, which is allowed).
        unsafe { reg::CoTaskMemFree(path.cast()) };
        found.filter(|p| !p.as_os_str().is_empty())
    }
    #[cfg(not(windows))]
    {
        let _ = guid;
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_last_access_setting() {
        // Missing on old Windows, which updates them.
        assert!(access_updates_from(None));
        assert!(access_updates_from(Some(0)));
        assert!(!access_updates_from(Some(1)));
        assert!(access_updates_from(Some(0x8000_0002)));
        assert!(!access_updates_from(Some(0x8000_0003)));
    }

    #[test]
    fn parses_guids() {
        let (a, b, c, d) = parse_guid("{6D809377-6AF0-444B-8957-A3773F02200E}").unwrap();
        assert_eq!((a, b, c), (0x6D80_9377, 0x6AF0, 0x444B));
        assert_eq!(d, [0x89, 0x57, 0xA3, 0x77, 0x3F, 0x02, 0x20, 0x0E]);
        assert!(parse_guid("{6D809377-6AF0-444B-8957-A3773F02200}").is_none());
        assert!(parse_guid("6D809377-6AF0-444B-8957-A3773F02200E").is_none());
        assert!(parse_guid("{6D809377-6AF0-444B-8957-A3773F02200G}").is_none());
        assert!(parse_guid("{ééé}").is_none());
    }

    /// Everything `list_dir` says about a folder, by name.
    fn listed(folder: &std::path::Path) -> std::collections::BTreeMap<std::ffi::OsString, (bool, bool, u64, Option<i64>)> {
        let mut all = std::collections::BTreeMap::new();
        list_dir(folder, |e| {
            let name = e.path_in(folder).file_name().unwrap().to_os_string();
            all.insert(name, (e.is_dir(), e.is_link(), e.bytes(), e.modified_ms()));
        })
        .unwrap();
        all
    }

    #[test]
    fn lists_a_folder_as_fs_metadata_sees_it() {
        use crate::test_util::{junction, set_age, temp_folder};
        let base = temp_folder("list-dir");
        let dir = base.join("dir");
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::write(dir.join("a.bin"), vec![0u8; 1234]).unwrap();
        std::fs::write(dir.join("empty.txt"), b"").unwrap();
        set_age(&dir.join("a.bin"), 400);
        set_age(&dir.join("sub"), 3);
        let linked = junction(&dir.join("link"), &dir.join("sub"));
        let all = listed(&dir);
        let mut names: Vec<_> = all.keys().map(|n| n.to_string_lossy().into_owned()).collect();
        names.sort();
        let mut expected = vec!["a.bin", "empty.txt", "sub"];
        if linked {
            expected.insert(2, "link");
        }
        assert_eq!(names, expected, "no . or ..");
        for entry in std::fs::read_dir(&dir).unwrap().flatten() {
            let md = entry.metadata().unwrap();
            let modified = md.modified().unwrap().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as i64;
            let (dir, link, bytes, when) = all[&entry.file_name()];
            // std calls a junction a link, not a folder; either way it is skipped before anything else.
            let dir = dir && !link;
            assert_eq!((dir, link, bytes, when), (md.is_dir(), is_link(&md), file_bytes(&md), Some(modified)), "{:?}", entry.file_name());
        }
        assert_eq!(all[std::ffi::OsStr::new("a.bin")].2, 1234);
        if linked {
            assert!(all[std::ffi::OsStr::new("link")].1, "a junction is a link");
        }
        // A folder with nothing in it, and one that is not there.
        assert!(listed(&dir.join("sub")).is_empty());
        let missing = list_dir(&base.join("missing"), |_| {}).unwrap_err();
        assert_eq!(missing.kind(), std::io::ErrorKind::NotFound);
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn lists_long_paths_and_names_that_are_not_unicode() {
        use std::os::windows::ffi::OsStringExt;
        let base = crate::test_util::temp_folder("list-dir-odd");
        // Deeper than the 260 characters plain Windows paths allow.
        let mut deep = base.clone();
        while deep.as_os_str().len() < 300 {
            deep.push("a-folder-name-of-some-length");
        }
        std::fs::create_dir_all(crate::test_util::verbatim(&deep)).unwrap();
        std::fs::write(crate::test_util::verbatim(&deep.join("deep.bin")), vec![0u8; 77]).unwrap();
        let all = listed(&deep);
        assert_eq!(all[std::ffi::OsStr::new("deep.bin")].2, 77);
        // A lone surrogate: allowed in a Windows name, not valid Unicode.
        let odd = std::ffi::OsString::from_wide(&[b'x' as u16, 0xD800, b'y' as u16]);
        std::fs::write(base.join(&odd), vec![0u8; 5]).unwrap();
        let mut seen = None;
        list_dir(&base, |e| {
            if e.name.contains(&0xD800) {
                seen = Some((e.path_in(&base), e.bytes()));
            }
        })
        .unwrap();
        let (path, bytes) = seen.unwrap();
        assert_eq!((path.file_name().unwrap(), bytes), (odd.as_os_str(), 5));
        assert_eq!(std::fs::metadata(&path).unwrap().len(), 5, "the path leads back to it");
        std::fs::remove_dir_all(crate::test_util::verbatim(&base)).unwrap();
    }

    #[test]
    fn dates_from_the_listing_match_the_system_time() {
        let at = |ms: u64| Entry { name: &[], attributes: 0, len: 0, written: FILETIME_1970 + ms * 10_000 }.modified_ms();
        assert_eq!(at(0), Some(0));
        assert_eq!(at(1_700_000_000_123), Some(1_700_000_000_123));
        // Before 1970, or no time at all.
        assert_eq!(Entry { name: &[], attributes: 0, len: 0, written: 5 }.modified_ms(), None);
        // Online-only cloud files take no room here.
        let cloud = Entry { name: &[], attributes: ATTR_RECALL_ON_DATA_ACCESS, len: 9_000, written: 0 };
        assert_eq!(cloud.bytes(), 0);
    }

    #[test]
    fn link_paths_count_every_reparse_point() {
        use crate::test_util::{junction, temp_folder};
        let base = temp_folder("link-path");
        std::fs::create_dir_all(base.join("real")).unwrap();
        assert!(!is_link_path(&base.join("real")));
        assert!(!is_link_path(&base.join("missing")), "a missing path is not a link");
        // A junction is a reparse point but not a symlink to std: is_link_path must agree with is_link.
        if junction(&base.join("link"), &base.join("real")) {
            let md = std::fs::symlink_metadata(base.join("link")).unwrap();
            assert!(is_link(&md));
            assert!(is_link_path(&base.join("link")));
            std::fs::remove_dir(base.join("link")).unwrap();
        }
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn recycles_only_paths_the_bin_can_hold() {
        use std::path::Path;
        let plain = |p: &str| recycle_path(Path::new(p)).map(|s| s.to_string_lossy().into_owned());
        assert_eq!(plain(r"C:\Users\mo\a.txt").as_deref(), Some(r"C:\Users\mo\a.txt"));
        assert_eq!(plain(r"\\?\C:\Users\mo\a.txt").as_deref(), Some(r"C:\Users\mo\a.txt"));
        assert_eq!(plain(r"\\?\UNC\server\share\a").as_deref(), Some(r"\\server\share\a"));
        assert_eq!(plain(r"\\?\Volume{0000}\a"), None, "no plain spelling");
        let long = format!(r"C:\{}", "a".repeat(258));
        assert_eq!(plain(&long), None, "260 characters with the nul is too many");
        let fits = format!(r"C:\{}", "a".repeat(256));
        assert!(plain(&fits).is_some());
        // node_modules-deep paths are refused before Windows is asked.
        let deep = format!(r"\\?\C:\{}", "node_modules\\pkg\\".repeat(20));
        assert_eq!(plain(&deep), None);
    }

    #[cfg(windows)]
    #[test]
    fn reads_this_account_from_its_token() {
        let sid = user_sid().unwrap();
        assert!(sid.starts_with("S-1-5-"), "{sid}");
        assert!(sid.split('-').count() >= 4, "{sid}");
        // Same answer as whoami, without starting it.
        let _ = is_elevated();
        assert!(system_dir().join("kernel32.dll").is_file(), "{}", system_dir().display());
        assert!(windows_dir().join("explorer.exe").is_file(), "{}", windows_dir().display());
        assert_eq!(system_program("cleanmgr.exe"), system_dir().join("cleanmgr.exe"));
    }

    #[cfg(windows)]
    #[test]
    fn finds_known_folders() {
        // LocalAppData.
        let local = known_folder("{F1B32785-6FBA-4FCF-9D55-7B8E7F157091}").unwrap();
        assert!(local.is_absolute(), "{}", local.display());
        assert!(known_folder("{00000000-0000-0000-0000-000000000000}").is_none());
    }
}
