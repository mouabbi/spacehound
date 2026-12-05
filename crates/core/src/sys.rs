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
