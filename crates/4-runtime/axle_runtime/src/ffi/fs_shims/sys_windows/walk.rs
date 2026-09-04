//! Listing one directory's entries.
//!
//! Entry: a [`CPath`] naming a directory, and a visitor. Exit: the visitor
//! called once per entry with the name as UTF-8, `.` and `..` excluded, and
//! `false` when the directory could not be listed at all.
//!
//! The visitor is handed the name alone. Addressing the child is
//! [`super::descend`]'s, which does it through the directory it holds open —
//! one place that turns a name into something acted on, which is the property
//! that keeps a link from being substituted between the two.

use super::ffi::{self, FindDataW, Handle, FIND_DATA_NAME_UNITS, INVALID_HANDLE_VALUE};
use super::wide::{self, WidePath};
use crate::fs_shims::path::CPath;

/// Longest UTF-8 rendering of one entry name: `cFileName` holds
/// [`FIND_DATA_NAME_UNITS`] UTF-16 units and no code point takes more than
/// four UTF-8 bytes per unit.
const MAX_ENTRY_NAME_BYTES: usize = FIND_DATA_NAME_UNITS * 4;

/// The `\\*` pattern appended to a directory to list its entries.
const FIND_ALL_SUFFIX: [u16; 2] = [b'\\' as u16, b'*' as u16];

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

/// Call `visit` with each entry name in `dir`'s directory (`.` and `..`
/// excluded). `visit` returns `false` to stop early.
///
/// `false` when the directory could not be listed. A name that will not render
/// as UTF-8 — NTFS permits unpaired surrogates — is **skipped**, and the
/// `RemoveDirectoryW` of the directory still holding it then fails, rather
/// than a tree being claimed gone while an entry remains.
///
/// The visitor takes the name alone. It used to be handed the path as well,
/// so a recursive caller could extend it in place; the caller now addresses a
/// child through the directory it holds open ([`super::descend`]), and a
/// listing that also handed out a mutable path would be a second way to name
/// the same child — the one whose second resolution the descent exists to
/// remove.
pub(in crate::fs_shims) fn visit_entries(
    dir: &CPath,
    visit: &mut dyn FnMut(&[u8]) -> bool,
) -> bool {
    let mut data = FindDataW::default();
    let find = find_first(dir, &mut data);
    if find == INVALID_HANDLE_VALUE {
        return false;
    }
    let mut name = [0u8; MAX_ENTRY_NAME_BYTES];
    loop {
        let units = wide::until_nul(&data.file_name);
        let is_self_or_parent = units == [b'.' as u16] || units == [b'.' as u16, b'.' as u16];
        if !is_self_or_parent {
            // A name that will not render is skipped whichever refusal it is:
            // the entry then survives and its parent's removal fails, which is
            // the direction this module runs in.
            if let Ok(len) = wide::narrow(units, &mut name) {
                if let Some(bytes) = name.get(..len) {
                    if !visit(bytes) {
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
