//! The Windows half of the filesystem seam.
//!
//! Failures are read off each call's own return value — a sentinel handle, a
//! zero, an `INVALID_FILE_ATTRIBUTES` — never off `GetLastError`.
//!
//! `GetFileAttributesExW` answers about the **entry**, not about what a
//! reparse point leads to, which is why `FILE_ATTRIBUTE_REPARSE_POINT` is one
//! of the attributes it can report; that makes it the exact query for
//! [`link_kind`]. [`kind`] and [`mtime_millis`] owe the opposite answer, so on
//! a reparse point — and only there — they open a handle without
//! `FILE_FLAG_OPEN_REPARSE_POINT` and ask about the target.
//!
//! Every widening happens inside a helper that returns before the directory
//! walk descends, so a walk frame holds a find handle and an entry name, never
//! a [`wide::WidePath`]. Those helpers carry `#[inline(never)]`, and that is
//! what makes the sentence true of the *compiled* walk: the inliner hoists a
//! callee's `alloca` into the caller's entry block, so an inlined helper would
//! put its buffer on every frame of the recursion at once. The claim is what
//! prices the conversion in [`wide::WidePath::for_win32`], which holds three
//! such buffers at its peak: three is a helper's frame, and it would be three
//! per level if any of these were inlined.

mod ffi;
mod wide;

use std::ptr;

use ffi::{
    ByHandleFileInformation, FileAttributeData, FindDataW, Handle, FILE_ATTRIBUTE_DIRECTORY,
    FILE_ATTRIBUTE_READONLY, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
    FILE_QUERY_ONLY, FILE_SHARE_ALL, FIND_DATA_NAME_UNITS, GET_FILE_EX_INFO_STANDARD,
    INVALID_FILE_ATTRIBUTES, INVALID_HANDLE_VALUE, OPEN_EXISTING,
};
use wide::WidePath;

use crate::fs_shims::path::{CPath, MAX_PATH_BYTES};
use crate::fs_shims::Kind;
use crate::os_time;

/// The separator written when building a child path.
pub(super) const SEPARATOR: u8 = b'/';

/// Whether `byte` separates two path components. Both forms: Win32 accepts a
/// slash wherever it accepts a backslash, and a path reaching this module may
/// carry either.
pub(super) fn is_separator(byte: u8) -> bool {
    byte == b'/' || byte == b'\\'
}

/// Longest UTF-8 rendering of one entry name: `cFileName` holds
/// [`FIND_DATA_NAME_UNITS`] UTF-16 units and no code point takes more than
/// four UTF-8 bytes per unit.
const MAX_ENTRY_NAME_BYTES: usize = FIND_DATA_NAME_UNITS * 4;

/// The `\*` pattern appended to a directory to list its entries.
const FIND_ALL_SUFFIX: [u16; 2] = [b'\\' as u16, b'*' as u16];

/// The entry's own attributes, without resolving a reparse point.
// The walk's stack budget is this attribute, not the source shape. Each of
// these builds a `WidePath` and returns before `remove_tree` descends, so at
// source level no walk frame holds one — but LLVM's inliner hoists a callee's
// `alloca` into the *caller's entry block*, which would put the buffer on every
// frame of the recursion instead of one at a time. `#[inline(never)]` is what
// makes the module header's claim a mechanism rather than a hope.
#[inline(never)]
fn attributes(path: &CPath) -> Option<FileAttributeData> {
    let wide = WidePath::for_win32(path.as_bytes(), &[])?;
    let mut data = FileAttributeData::default();
    // SAFETY: `wide` is NUL-terminated and lives across the call; `data` is a
    // live `WIN32_FILE_ATTRIBUTE_DATA` matching the info level, only written.
    let ok =
        unsafe { ffi::GetFileAttributesExW(wide.as_ptr(), GET_FILE_EX_INFO_STANDARD, &mut data) };
    if ok == 0 || data.attributes == INVALID_FILE_ATTRIBUTES {
        return None;
    }
    Some(data)
}

/// The attributes of what `path` finally names, resolving reparse points.
/// No access rights, so it answers for a file the process may not read; backup
/// semantics, so a *directory* handle opens at all.
#[inline(never)]
fn resolved(path: &CPath) -> Option<ByHandleFileInformation> {
    let wide = WidePath::for_win32(path.as_bytes(), &[])?;
    // SAFETY: `wide` is NUL-terminated and lives across the call; the null
    // security descriptor and template are the documented defaults.
    let handle = unsafe {
        ffi::CreateFileW(
            wide.as_ptr(),
            FILE_QUERY_ONLY,
            FILE_SHARE_ALL,
            ptr::null_mut(),
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS,
            ptr::null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return None;
    }
    let mut info = ByHandleFileInformation::default();
    // SAFETY: `handle` is live; `info` is a live
    // `BY_HANDLE_FILE_INFORMATION` the call only writes.
    let ok = unsafe { ffi::GetFileInformationByHandle(handle, &mut info) };
    // SAFETY: `handle` is the one opened above and is not used after.
    unsafe { ffi::CloseHandle(handle) };
    if ok == 0 {
        return None;
    }
    Some(info)
}

/// A directory-or-file verdict from an attribute word. Windows reports no
/// third object in this namespace, so [`Kind::Other`] is reserved for a
/// reparse point, which only [`link_kind`] surfaces.
fn kind_of(attributes: u32) -> Kind {
    if attributes & FILE_ATTRIBUTE_DIRECTORY != 0 {
        Kind::Directory
    } else {
        Kind::File
    }
}

/// What exists at `path`, following reparse points.
pub(super) fn kind(path: &CPath) -> Kind {
    let Some(data) = attributes(path) else {
        return Kind::Missing;
    };
    if data.attributes & FILE_ATTRIBUTE_REPARSE_POINT == 0 {
        return kind_of(data.attributes);
    }
    resolved(path).map_or(Kind::Missing, |info| kind_of(info.attributes))
}

/// What exists at `path` **without** following reparse points: a symlink, a
/// junction or a mount point answers [`Kind::Other`], which is what makes the
/// recursive remove delete the link rather than its target.
pub(super) fn link_kind(path: &CPath) -> Kind {
    let Some(data) = attributes(path) else {
        return Kind::Missing;
    };
    if data.attributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Kind::Other;
    }
    kind_of(data.attributes)
}

/// Modification time in milliseconds since the Unix epoch, following reparse
/// points. `None` when the path cannot be queried.
pub(super) fn mtime_millis(path: &CPath) -> Option<i64> {
    let data = attributes(path)?;
    let ticks = if data.attributes & FILE_ATTRIBUTE_REPARSE_POINT == 0 {
        data.last_write_time.ticks()
    } else {
        resolved(path)?.last_write_time.ticks()
    };
    Some(os_time::filetime_unix_millis(ticks))
}

/// Create the directory at `path`; its parent must exist. `true` when it was
/// created; an existing directory is the platform's own failure.
#[inline(never)]
pub(super) fn create_dir(path: &CPath) -> bool {
    let Some(wide) = WidePath::for_win32(path.as_bytes(), &[]) else {
        return false;
    };
    // SAFETY: `wide` is NUL-terminated and lives across the call; a null
    // security descriptor inherits the default.
    unsafe { ffi::CreateDirectoryW(wide.as_ptr(), ptr::null_mut()) != 0 }
}

/// Remove whatever `path` names, provided it is not a plain directory. A
/// reparse point carrying the directory attribute goes through
/// `RemoveDirectoryW`, which deletes **the link**; `DeleteFileW` refuses it.
/// Nothing under the target is touched either way.
///
/// A read-only entry is deleted, not refused: the attribute is cleared and the
/// delete retried once. Windows refuses to unlink such an entry, and a file
/// carrying the bit is ordinary — an archive extracts them, a version-control
/// checkout sets them — so one of them anywhere in a tree would otherwise make
/// the whole recursive remove fail. The bit is put back when the retry fails
/// too, so a refused removal leaves the tree exactly as it was found.
#[inline(never)]
pub(super) fn remove_entry(path: &CPath) -> bool {
    let Some(wide) = WidePath::for_win32(path.as_bytes(), &[]) else {
        return false;
    };
    let found = attributes(path);
    let is_directory_shaped = found.is_some_and(|d| d.attributes & FILE_ATTRIBUTE_DIRECTORY != 0);
    if unlink(&wide, is_directory_shaped) {
        return true;
    }
    let Some(data) = found.filter(|d| d.attributes & FILE_ATTRIBUTE_READONLY != 0) else {
        return false;
    };
    // SAFETY: `wide` is NUL-terminated and lives across the call.
    unsafe { ffi::SetFileAttributesW(wide.as_ptr(), data.attributes & !FILE_ATTRIBUTE_READONLY) };
    if unlink(&wide, is_directory_shaped) {
        return true;
    }
    // SAFETY: as above — restoring the word the query answered with.
    unsafe { ffi::SetFileAttributesW(wide.as_ptr(), data.attributes) };
    false
}

/// The one delete call, chosen by shape: a directory-shaped entry is a
/// reparse point here (a plain directory reaches [`remove_empty_dir`]), and
/// `RemoveDirectoryW` deletes the link without touching what it points at.
fn unlink(wide: &WidePath, is_directory_shaped: bool) -> bool {
    // SAFETY: `wide` is NUL-terminated and lives across the call.
    unsafe {
        if is_directory_shaped {
            ffi::RemoveDirectoryW(wide.as_ptr()) != 0
        } else {
            ffi::DeleteFileW(wide.as_ptr()) != 0
        }
    }
}

/// Remove the directory at `path`, which must already be empty.
#[inline(never)]
pub(super) fn remove_empty_dir(path: &CPath) -> bool {
    let Some(wide) = WidePath::for_win32(path.as_bytes(), &[]) else {
        return false;
    };
    // SAFETY: `wide` is NUL-terminated and lives across the call.
    unsafe { ffi::RemoveDirectoryW(wide.as_ptr()) != 0 }
}

/// Open the listing of `path`'s directory, seeding `data` with its first
/// entry. A separate function so its UTF-16 buffer is released before the
/// caller descends.
#[inline(never)]
fn find_first(path: &CPath, data: &mut FindDataW) -> Handle {
    let Some(wide) = WidePath::for_win32(path.as_bytes(), &FIND_ALL_SUFFIX) else {
        return INVALID_HANDLE_VALUE;
    };
    // SAFETY: `wide` is NUL-terminated and lives across the call; `data` is a
    // live `WIN32_FIND_DATAW` the call only writes.
    unsafe { ffi::FindFirstFileW(wide.as_ptr(), data) }
}

/// Call `visit` with each entry name in `path`'s directory (`.` and `..`
/// excluded), handing `path` back so it can be extended in place. `visit`
/// returns `false` to stop early.
///
/// `false` when the directory could not be listed. A name that will not render
/// as UTF-8 — NTFS permits unpaired surrogates — is **skipped**, and the
/// `RemoveDirectoryW` of the directory still holding it then fails, rather
/// than a tree being claimed gone while an entry remains.
pub(super) fn read_dir(path: &mut CPath, visit: &mut dyn FnMut(&mut CPath, &[u8]) -> bool) -> bool {
    let mut data = FindDataW::default();
    let find = find_first(path, &mut data);
    if find == INVALID_HANDLE_VALUE {
        return false;
    }
    let mut name = [0u8; MAX_ENTRY_NAME_BYTES];
    loop {
        let units = wide::until_nul(&data.file_name);
        let is_self_or_parent = units == [b'.' as u16] || units == [b'.' as u16, b'.' as u16];
        if !is_self_or_parent {
            if let Some(len) = wide::narrow(units, &mut name) {
                if let Some(bytes) = name.get(..len) {
                    if !visit(path, bytes) {
                        break;
                    }
                }
            }
        }
        // SAFETY: `find` is live; `data` is a live `WIN32_FIND_DATAW` the
        // call only writes.
        if unsafe { ffi::FindNextFileW(find, &mut data) } == 0 {
            break;
        }
    }
    // SAFETY: `find` is the handle opened above and is not used after.
    unsafe { ffi::FindClose(find) };
    true
}

/// Fill `out` from a Win32 out-parameter pair reporting units written.
/// `false` on a zero count, a count at or past the buffer (did not fit), or
/// units that do not render as UTF-8.
fn fill_from_units(out: &mut CPath, wide: &WidePath, units: usize) -> bool {
    let Some(written) = wide.written(units) else {
        return false;
    };
    if written.is_empty() {
        return false;
    }
    let mut bytes = [0u8; MAX_PATH_BYTES];
    match wide::narrow(written, &mut bytes) {
        Some(len) => match bytes.get(..len) {
            Some(slice) => out.set(slice),
            None => false,
        },
        None => false,
    }
}

/// Fill `out` with this process's working directory.
pub(super) fn current_dir(out: &mut CPath) -> bool {
    let mut wide = WidePath::empty();
    let (buf, cap) = wide.as_out();
    // SAFETY: `buf` is a live array of `cap` units, which is what the call is
    // told it may write.
    let units = unsafe { ffi::GetCurrentDirectoryW(cap, buf) } as usize;
    fill_from_units(out, &wide, units)
}

/// Fill `out` with this process's executable path. A null module handle asks
/// for the image the process was started from, which is what `Path::exe()`
/// means.
pub(super) fn current_exe(out: &mut CPath) -> bool {
    let mut wide = WidePath::empty();
    let (buf, cap) = wide.as_out();
    // SAFETY: `buf` is a live array of `cap` units, and a null module handle
    // is this process's own image.
    let units = unsafe { ffi::GetModuleFileNameW(ptr::null_mut(), buf, cap) } as usize;
    // A short buffer truncates and reports exactly `cap`; `written` rejects
    // that count, so a truncated path is refused rather than returned.
    fill_from_units(out, &wide, units)
}
