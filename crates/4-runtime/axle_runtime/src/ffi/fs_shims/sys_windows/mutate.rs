//! Creating one directory, and removing one entry.
//!
//! One level only: the recursive walk lives in [`crate::fs_shims::abi`], and
//! what reaches here has already been classified without following a link. So
//! a directory-shaped entry at this door is a reparse point, never a real
//! directory — which is why the delete verb is chosen by shape.
//!
//! Entry: a [`CPath`]. Exit: whether the operation happened, read off each
//! call's own return value.

use core::ptr;

use super::ffi::{self, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_READONLY};
use super::query::attributes;
use super::wide::WidePath;
use crate::fs_shims::path::CPath;

/// Create the directory at `path`; its parent must exist. `true` when it was
/// created; an existing directory is the platform's own failure.
#[inline(never)]
pub(in crate::fs_shims) fn create_dir(path: &CPath) -> bool {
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
pub(in crate::fs_shims) fn remove_entry(path: &CPath) -> bool {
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
pub(in crate::fs_shims) fn remove_empty_dir(path: &CPath) -> bool {
    let Some(wide) = WidePath::for_win32(path.as_bytes(), &[]) else {
        return false;
    };
    // SAFETY: `wide` is NUL-terminated and lives across the call.
    unsafe { ffi::RemoveDirectoryW(wide.as_ptr()) != 0 }
}
