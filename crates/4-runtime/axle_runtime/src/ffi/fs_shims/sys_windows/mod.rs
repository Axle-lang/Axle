//! The Windows half of the filesystem seam.
//!
//! Failures are read off each call's own return value — a sentinel handle, a
//! zero, an `INVALID_FILE_ATTRIBUTES` — never off `GetLastError`.
//!
//! One file per thing the seam does: [`query`] asks what is at a path,
//! [`mutate`] creates and removes one entry, [`open`] opens one for reading
//! or writing, [`walk`] lists a directory, [`process_path`] answers the two
//! paths that describe the process rather than a file. [`ffi`] is the Win32 surface itself and [`wide`] the UTF-8 to
//! UTF-16 conversion every one of them goes through.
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

mod descend;
mod ffi;
mod mutate;
mod open;
mod process_path;
mod query;
mod walk;
mod wide;

// The seam's own surface, gathered here so `fs_shims` names one module and
// this file stays the map of which one answers what.
pub(super) use descend::{
    child_link_kind, open_child_dir_nofollow, open_dir_nofollow, read_dir_in, remove_child_dir,
    unlink_child, DirHandle,
};
pub(super) use mutate::{create_dir, remove_empty_dir, remove_entry};
pub(super) use open::{is_regular_file, open_file};
pub(super) use process_path::{current_dir, current_exe, set_current_dir};
pub(super) use query::{kind, link_kind, mtime_millis};

/// The separator written when building a child path.
pub(super) const SEPARATOR: u8 = b'/';

/// Whether `byte` separates two path components. Both forms: Win32 accepts a
/// slash wherever it accepts a backslash, and a path reaching this module may
/// carry either.
pub(super) fn is_separator(byte: u8) -> bool {
    byte == b'/' || byte == b'\\'
}
