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

/// True when the path itself is a junction or symbolic link, looked at
/// without following it. False when it cannot be read.
pub fn is_link_path(path: &std::path::Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|md| md.file_type().is_symlink())
}

/// Bytes a file takes on this disk. Online-only cloud files take none.
pub fn file_bytes(md: &Metadata) -> u64 {
    let a = attributes(md);
    if a & (ATTR_OFFLINE | ATTR_RECALL_ON_OPEN | ATTR_RECALL_ON_DATA_ACCESS) != 0 {
        return 0;
    }
    md.len()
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
        // A list of paths, each nul-terminated, ending with an extra nul.
        let from: Vec<u16> = absolute.as_os_str().encode_wide().chain([0, 0]).collect();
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
        if code != 0 {
            return Err(format!("Windows refused (code {code:#x}); the file may be in use"));
        }
        let aborted = op.aborted;
        if aborted != 0 {
            return Err("cancelled".into());
        }
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        Err("the Recycle Bin is only on Windows".into())
    }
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

    #[cfg(windows)]
    #[test]
    fn finds_known_folders() {
        // LocalAppData.
        let local = known_folder("{F1B32785-6FBA-4FCF-9D55-7B8E7F157091}").unwrap();
        assert!(local.is_absolute(), "{}", local.display());
        assert!(known_folder("{00000000-0000-0000-0000-000000000000}").is_none());
    }
}
