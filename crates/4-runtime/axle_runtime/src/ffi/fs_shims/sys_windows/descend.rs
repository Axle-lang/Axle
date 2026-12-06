//! Descending a directory tree while holding each level open.
//!
//! Entry: a [`CPath`] naming a directory. Exit: a [`DirHandle`] the recursive
//! remove asks every question of, and which refuses a reparse point at the
//! moment it opens.
//!
//! # What the handle is for
//!
//! A walk that asks what an entry *is* and then opens it by path asks two
//! questions about two moments. Someone able to write in the tree can put a
//! directory link where the real subdirectory was in between, and the second
//! call follows it — the target gets enumerated and unlinked.
//!
//! Win32 has no `openat`, so a child is still named by a path. What closes the
//! window instead is that the parent is **held**: the handle is opened without
//! `FILE_SHARE_DELETE`, so while the walk is inside it the directory cannot be
//! renamed or deleted by anyone, and the path that names its children keeps
//! naming the same children. The child itself is then opened with
//! `FILE_FLAG_OPEN_REPARSE_POINT`, which returns the link rather than its
//! target, and a link is refused rather than descended.
//!
//! The unix half reaches the same guarantee by a different mechanism —
//! `openat` / `fstatat` / `unlinkat` against a descriptor, where the kernel
//! resolves the name once. Both are the same promise: no second resolution of
//! a name between deciding and acting.
//!
//! # Stack
//!
//! Every helper that builds a child path or a UTF-16 buffer is
//! `#[inline(never)]`, for the reason [`super`]'s header gives: the inliner
//! hoists a callee's `alloca` into the caller's entry block, and this caller is
//! a bounded recursion. A path buffer that is one helper's frame would become
//! one per level.

use core::ptr;

use super::ffi::{
    self, ByHandleFileInformation, Handle, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT,
    FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_QUERY_ONLY,
    FILE_SHARE_READ_WRITE, INVALID_HANDLE_VALUE, OPEN_EXISTING,
};
use super::walk::visit_entries;
use super::wide::WidePath;
use super::{mutate, query};
use crate::fs_shims::path::CPath;
use crate::fs_shims::Kind;

/// One directory, held open for as long as the walk is inside it.
///
/// The path travels with the handle because Win32 names a child by path; the
/// handle is what makes that path still mean the same directory.
pub(in crate::fs_shims) struct DirHandle {
    handle: Handle,
    path: CPath,
}

impl Drop for DirHandle {
    fn drop(&mut self) {
        // SAFETY: `handle` came from `CreateFileW` below, is owned by this
        // value, and nothing uses it after the drop.
        unsafe { ffi::CloseHandle(self.handle) };
    }
}

/// Open the directory `path` names, refusing a reparse point and anything
/// that is not a directory.
pub(in crate::fs_shims) fn open_dir_nofollow(path: &CPath) -> Option<DirHandle> {
    let handle = open_handle(path)?;
    let mut held = DirHandle {
        handle,
        path: CPath::empty(),
    };
    if !held.path.set(path.as_bytes()) {
        return None;
    }
    is_plain_directory(held.handle).then_some(held)
}

/// Open the child directory `name` of `parent`, refusing a reparse point.
///
/// Safe to name by path: `parent` is held, so nothing can rename or delete it
/// while this runs, and the child is opened without following.
pub(in crate::fs_shims) fn open_child_dir_nofollow(
    parent: &DirHandle,
    name: &[u8],
) -> Option<DirHandle> {
    let child = child_path(parent, name)?;
    open_dir_nofollow(&child)
}

/// What `name` is inside `dir`, without resolving a reparse point.
pub(in crate::fs_shims) fn child_link_kind(dir: &DirHandle, name: &[u8]) -> Kind {
    match child_path(dir, name) {
        Some(child) => query::link_kind(&child),
        None => Kind::Missing,
    }
}

/// Unlink `name` inside `dir`, provided it is not a directory.
pub(in crate::fs_shims) fn unlink_child(dir: &DirHandle, name: &[u8]) -> bool {
    child_path(dir, name).is_some_and(|child| mutate::remove_entry(&child))
}

/// Remove the child directory `name` of `dir`, which must already be empty.
///
/// A directory link is removed by this call too: `RemoveDirectoryW` deletes
/// the reparse point and never the tree behind it.
pub(in crate::fs_shims) fn remove_child_dir(dir: &DirHandle, name: &[u8]) -> bool {
    child_path(dir, name).is_some_and(|child| mutate::remove_empty_dir(&child))
}

/// Call `visit` with each entry name in `dir` (`.` and `..` excluded).
/// `visit` returns `false` to stop early; `false` here means the directory
/// could not be listed at all.
pub(in crate::fs_shims) fn read_dir_in(
    dir: &DirHandle,
    visit: &mut dyn FnMut(&[u8]) -> bool,
) -> bool {
    visit_entries(&dir.path, visit)
}

/// `parent.path` with `name` appended. `None` when the result would not fit,
/// which leaves the entry in place for the parent's removal to fail on.
#[inline(never)]
fn child_path(parent: &DirHandle, name: &[u8]) -> Option<CPath> {
    let mut child = CPath::empty();
    if !child.set(parent.path.as_bytes()) || !child.push(name) {
        return None;
    }
    Some(child)
}

/// `CreateFileW` with no access rights, backup semantics so a directory opens
/// at all, and **`FILE_FLAG_OPEN_REPARSE_POINT`** so a link opens as the link.
///
/// The share mode is the load-bearing part: `FILE_SHARE_DELETE` is left out,
/// so nothing can rename or delete this directory while the walk holds it.
#[inline(never)]
fn open_handle(path: &CPath) -> Option<Handle> {
    let wide = WidePath::for_win32(path.as_bytes(), &[])?;
    // SAFETY: `wide` is NUL-terminated and lives across the call; the null
    // security descriptor and template are the documented defaults.
    let handle = unsafe {
        ffi::CreateFileW(
            wide.as_ptr(),
            FILE_QUERY_ONLY,
            FILE_SHARE_READ_WRITE,
            ptr::null_mut(),
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
            ptr::null_mut(),
        )
    };
    (handle != INVALID_HANDLE_VALUE).then_some(handle)
}

/// Whether the held object is a directory and not a reparse point.
///
/// Asked of the **handle**, not of the path: the handle is the object this
/// walk will descend, and a second query by name could answer about something
/// else.
fn is_plain_directory(handle: Handle) -> bool {
    let mut info = ByHandleFileInformation::default();
    // SAFETY: `handle` is live and `info` is a live `BY_HANDLE_FILE_INFORMATION`
    // the call only writes.
    if unsafe { ffi::GetFileInformationByHandle(handle, &mut info) } == 0 {
        return false;
    }
    info.attributes & FILE_ATTRIBUTE_DIRECTORY != 0
        && info.attributes & FILE_ATTRIBUTE_REPARSE_POINT == 0
}
