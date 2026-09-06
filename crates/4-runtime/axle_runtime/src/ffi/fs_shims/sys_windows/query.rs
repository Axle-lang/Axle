//! Asking what is at a path, and what it leads to.
//!
//! The whole reason there are two queries: `GetFileAttributesExW` answers
//! about the **entry**, so it can report `FILE_ATTRIBUTE_REPARSE_POINT`, and
//! that makes it the exact call for [`link_kind`]. [`kind`] and
//! [`mtime_millis`] owe the opposite answer, so on a reparse point — and only
//! there — they open a handle without `FILE_FLAG_OPEN_REPARSE_POINT` and ask
//! about the target.
//!
//! Entry: a [`CPath`]. Exit: a verdict or a time; a path that cannot be
//! queried is [`Kind::Missing`] rather than an error, which is the ABI's own
//! contract.

use std::ptr;

use super::ffi::{
    self, ByHandleFileInformation, FileAttributeData, FILE_ATTRIBUTE_DIRECTORY,
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_QUERY_ONLY, FILE_SHARE_ALL,
    GET_FILE_EX_INFO_STANDARD, INVALID_FILE_ATTRIBUTES, INVALID_HANDLE_VALUE, OPEN_EXISTING,
};
use super::wide::WidePath;
use crate::fs_shims::path::CPath;
use crate::fs_shims::Kind;
use crate::os_time;

/// The entry's own attributes, without resolving a reparse point.
// The walk's stack budget is this attribute, not the source shape. Each of
// these builds a `WidePath` and returns before `remove_tree` descends, so at
// source level no walk frame holds one — but LLVM's inliner hoists a callee's
// `alloca` into the *caller's entry block*, which would put the buffer on every
// frame of the recursion instead of one at a time. `#[inline(never)]` is what
// makes the module header's claim a mechanism rather than a hope.
#[inline(never)]
pub(super) fn attributes(path: &CPath) -> Option<FileAttributeData> {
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
pub(in crate::fs_shims) fn kind(path: &CPath) -> Kind {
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
pub(in crate::fs_shims) fn link_kind(path: &CPath) -> Kind {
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
pub(in crate::fs_shims) fn mtime_millis(path: &CPath) -> Option<i64> {
    let data = attributes(path)?;
    let ticks = if data.attributes & FILE_ATTRIBUTE_REPARSE_POINT == 0 {
        data.last_write_time.ticks()
    } else {
        resolved(path)?.last_write_time.ticks()
    };
    Some(os_time::filetime_unix_millis(ticks))
}
