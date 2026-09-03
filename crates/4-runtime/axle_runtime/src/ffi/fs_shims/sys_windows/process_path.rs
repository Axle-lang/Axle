//! The two paths that describe the process rather than a file: its working
//! directory and its own image.
//!
//! Both take the same shape — a Win32 out-parameter pair, a count of units
//! written — so the count's three failure reports are read in one place.
//!
//! Entry: a caller-owned [`CPath`]. Exit: whether it was filled; a path that
//! did not fit, or that does not render as UTF-8, is refused rather than cut.

use std::ptr;

use super::ffi;
use super::wide::{self, WidePath};
use crate::fs_shims::path::{CPath, MAX_PATH_BYTES};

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
pub(in crate::fs_shims) fn current_dir(out: &mut CPath) -> bool {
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
pub(in crate::fs_shims) fn current_exe(out: &mut CPath) -> bool {
    let mut wide = WidePath::empty();
    let (buf, cap) = wide.as_out();
    // SAFETY: `buf` is a live array of `cap` units, and a null module handle
    // is this process's own image.
    let units = unsafe { ffi::GetModuleFileNameW(ptr::null_mut(), buf, cap) } as usize;
    // A short buffer truncates and reports exactly `cap`; `written` rejects
    // that count, so a truncated path is refused rather than returned.
    fill_from_units(out, &wide, units)
}
