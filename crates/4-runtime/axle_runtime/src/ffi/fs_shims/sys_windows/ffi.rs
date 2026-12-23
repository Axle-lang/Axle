//! The Win32 surface this seam calls, declared rather than taken from
//! `windows-sys`, for the reason [`crate::os_time`]'s block gives: a
//! dependency whose crate graph the linker must walk is the opposite of what
//! this area is for.
//!
//! Layouts are the SDK's, field for field. A field nothing here reads is still
//! declared: the struct's *size* is part of `FindFirstFileW`'s contract.

use core::ffi::c_void;

/// Declared once for every Windows seam in [`crate::win32`]; re-exported so
/// this seam's callers keep spelling it beside the calls only it makes.
pub(super) use crate::win32::CloseHandle;

/// A Win32 kernel object handle.
pub(super) type Handle = *mut c_void;

/// What `GetFileAttributesExW` answers for a path it could not query.
pub(super) const INVALID_FILE_ATTRIBUTES: u32 = 0xFFFF_FFFF;
/// What `FindFirstFileW` answers when it opened nothing.
pub(super) const INVALID_HANDLE_VALUE: Handle = -1isize as Handle;

/// The entry is marked read-only. Both delete verbs refuse such an entry, so
/// a recursive remove clears the bit and retries rather than reporting a tree
/// it could have deleted as undeletable.
pub(super) const FILE_ATTRIBUTE_READONLY: u32 = 0x0000_0001;
/// The entry is a directory.
pub(super) const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x0000_0010;
/// The entry is a reparse point — symlink, junction, mount point. Never
/// walked through; see `link_kind`.
pub(super) const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0000_0400;

/// `GetFileExInfoStandard`, the only info level this module asks for.
pub(super) const GET_FILE_EX_INFO_STANDARD: i32 = 0;

/// No access rights: enough to query metadata, and it works on a file the
/// process may not read.
pub(super) const FILE_QUERY_ONLY: u32 = 0;
/// Everyone else keeps reading, writing and deleting: this is a metadata
/// peek, not a claim on the file.
pub(super) const FILE_SHARE_ALL: u32 = 0x0000_0007;
/// `OPEN_EXISTING` — fail rather than create.
pub(super) const OPEN_EXISTING: u32 = 3;
/// Required to open a *directory* handle at all, and harmless on a file.
pub(super) const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;

/// Open a reparse point as the reparse point, rather than following it to
/// what it names. The Windows spelling of `O_NOFOLLOW`, and what lets the
/// recursive remove refuse a directory link instead of descending into it.
pub(super) const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;

/// Read and write may be shared while this handle is held; **delete may
/// not**. That omission is a mechanism, not an oversight: a directory the
/// walk holds cannot be renamed or deleted by anyone else, so the path that
/// names its children keeps naming the same children for as long as the walk
/// is inside it.
pub(super) const FILE_SHARE_READ_WRITE: u32 = 0x0000_0003;

/// A Win32 `FILETIME`: 100-nanosecond intervals since 1601-01-01, in two
/// 32-bit halves.
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub(super) struct Filetime {
    pub(super) low: u32,
    pub(super) high: u32,
}

impl Filetime {
    /// The two halves as the single tick count they encode.
    pub(super) fn ticks(self) -> u64 {
        (u64::from(self.high) << 32) | u64::from(self.low)
    }
}

/// `WIN32_FILE_ATTRIBUTE_DATA`.
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub(super) struct FileAttributeData {
    pub(super) attributes: u32,
    pub(super) creation_time: Filetime,
    pub(super) last_access_time: Filetime,
    pub(super) last_write_time: Filetime,
    pub(super) size_high: u32,
    pub(super) size_low: u32,
}

/// `BY_HANDLE_FILE_INFORMATION`.
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub(super) struct ByHandleFileInformation {
    pub(super) attributes: u32,
    pub(super) creation_time: Filetime,
    pub(super) last_access_time: Filetime,
    pub(super) last_write_time: Filetime,
    pub(super) volume_serial_number: u32,
    pub(super) size_high: u32,
    pub(super) size_low: u32,
    pub(super) number_of_links: u32,
    pub(super) file_index_high: u32,
    pub(super) file_index_low: u32,
}

/// The SDK's `MAX_PATH`: the longest path, NUL included, the `…W` entry points
/// accept in their ordinary form. Past it a path must be handed over in the
/// verbatim form (see `wide::WidePath::for_win32`), which is what lifts the
/// bound.
pub(super) const LEGACY_PATH_UNITS: usize = 260;

/// `CreateDirectoryW` refuses a path within twelve units of
/// [`LEGACY_PATH_UNITS`] — it reserves the difference for an `8.3` child name —
/// so the threshold the verbatim form is chosen at is this one, not `MAX_PATH`
/// itself. One threshold for every verb: a directory is the strictest of them,
/// and a path handed over verbatim earlier than it had to be addresses the
/// same file.
pub(super) const LEGACY_DIR_UNITS: usize = LEGACY_PATH_UNITS - 12;

/// UTF-16 units in `WIN32_FIND_DATAW::cFileName` — the SDK's `MAX_PATH`,
/// which bounds one entry's name even where the path to it is longer.
pub(super) const FIND_DATA_NAME_UNITS: usize = 260;

/// `WIN32_FIND_DATAW`.
/// No `Copy`: the struct carries two inline name arrays, and this one lives on
/// a frame inside the recursive directory walk — an implicit move-copy there is
/// stack the walk's depth bound was not priced against.
#[repr(C)]
pub(super) struct FindDataW {
    pub(super) attributes: u32,
    pub(super) creation_time: Filetime,
    pub(super) last_access_time: Filetime,
    pub(super) last_write_time: Filetime,
    pub(super) size_high: u32,
    pub(super) size_low: u32,
    pub(super) reserved0: u32,
    pub(super) reserved1: u32,
    pub(super) file_name: [u16; FIND_DATA_NAME_UNITS],
    pub(super) alternate_file_name: [u16; 14],
}

impl Default for FindDataW {
    fn default() -> FindDataW {
        FindDataW {
            attributes: 0,
            creation_time: Filetime::default(),
            last_access_time: Filetime::default(),
            last_write_time: Filetime::default(),
            size_high: 0,
            size_low: 0,
            reserved0: 0,
            reserved1: 0,
            file_name: [0u16; FIND_DATA_NAME_UNITS],
            alternate_file_name: [0u16; 14],
        }
    }
}

extern "system" {
    pub(super) fn GetFileAttributesExW(
        name: *const u16,
        info_level: i32,
        info: *mut FileAttributeData,
    ) -> i32;
    pub(super) fn CreateFileW(
        name: *const u16,
        desired_access: u32,
        share_mode: u32,
        security: *mut c_void,
        disposition: u32,
        flags: u32,
        template: Handle,
    ) -> Handle;
    pub(super) fn GetFileType(file: Handle) -> u32;
    pub(super) fn GetFileInformationByHandle(
        file: Handle,
        info: *mut ByHandleFileInformation,
    ) -> i32;
    pub(super) fn CreateDirectoryW(name: *const u16, security: *mut c_void) -> i32;
    pub(super) fn DeleteFileW(name: *const u16) -> i32;
    pub(super) fn SetFileAttributesW(name: *const u16, attributes: u32) -> i32;
    pub(super) fn RemoveDirectoryW(name: *const u16) -> i32;
    pub(super) fn GetFullPathNameW(
        name: *const u16,
        len: u32,
        buf: *mut u16,
        file_part: *mut *mut u16,
    ) -> u32;
    pub(super) fn GetCurrentDirectoryW(len: u32, buf: *mut u16) -> u32;
    pub(super) fn SetCurrentDirectoryW(name: *const u16) -> i32;
    pub(super) fn GetModuleFileNameW(module: Handle, buf: *mut u16, len: u32) -> u32;
    pub(super) fn FindFirstFileW(name: *const u16, data: *mut FindDataW) -> Handle;
    pub(super) fn FindNextFileW(find: Handle, data: *mut FindDataW) -> i32;
    pub(super) fn FindClose(find: Handle) -> i32;
}
