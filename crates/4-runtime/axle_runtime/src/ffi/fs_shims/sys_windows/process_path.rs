//! The two paths that describe the process rather than a file: its working
//! directory and its own image.
//!
//! Both take the same shape — a Win32 out-parameter pair, a count of units
//! written — so the count's three failure reports are read in one place.
//!
//! Entry: a caller-owned [`CPath`]. Exit: whether it was filled, and when it
//! was not, **which** refusal it was. A path that did not fit, or that does
//! not render as UTF-8, is refused rather than cut — and the two do not get
//! fixed the same way, so they do not arrive as one answer.

use core::ptr;

use super::ffi;
use super::wide::{self, WidePath};
use crate::fs_shims::path::{CPath, MAX_PATH_BYTES};
use crate::fs_shims::PathRefusal;

/// Fill `out` from a Win32 out-parameter pair reporting units written, or say
/// which of the four refusals it was.
///
/// They are separated because they are not one condition. The count being
/// rejected is the platform declining or reporting a truncation; an unpaired
/// surrogate is the *filesystem's* content, which NTFS permits and no bigger
/// buffer fixes; and a UTF-8 form past the path bound is this runtime's limit.
/// Collapsing them onto `false` sent every one of them to the program as "the
/// request failed", and two of the three are actionable.
fn fill_from_units(out: &mut CPath, wide: &WidePath, units: usize) -> Result<(), PathRefusal> {
    // A count at or past the buffer is how these calls report "it did not
    // fit", and a zero count is the sizing query that wrote nothing.
    let Some(written) = wide.written(units) else {
        return Err(PathRefusal::TooLong);
    };
    if written.is_empty() {
        return Err(PathRefusal::Unavailable);
    }
    let mut bytes = [0u8; MAX_PATH_BYTES];
    let len = wide::narrow(written, &mut bytes)?;
    let slice = bytes.get(..len).ok_or(PathRefusal::TooLong)?;
    if out.set(slice) {
        Ok(())
    } else {
        Err(PathRefusal::TooLong)
    }
}

/// Fill `out` with this process's working directory.
pub(in crate::fs_shims) fn current_dir(out: &mut CPath) -> Result<(), PathRefusal> {
    let mut wide = WidePath::empty();
    let (buf, cap) = wide.as_out();
    // SAFETY: `buf` is a live array of `cap` units, which is what the call is
    // told it may write.
    let units = unsafe { ffi::GetCurrentDirectoryW(cap, buf) } as usize;
    fill_from_units(out, &wide, units)
}

/// Move this process's working directory to `path`. `true` when it moved.
///
/// A path long enough to be promoted to the `\\?\` form is refused by the
/// platform rather than by this function, and that is the right answer: Windows
/// caps a *working directory* at `MAX_PATH` whatever the file APIs accept, so
/// there is no spelling of a longer one that would have worked.
pub(in crate::fs_shims) fn set_current_dir(path: &CPath) -> bool {
    let Some(wide) = WidePath::for_win32(path.as_bytes(), &[]) else {
        return false;
    };
    // SAFETY: `wide` is NUL-terminated and lives across the call, which only
    // reads it.
    unsafe { ffi::SetCurrentDirectoryW(wide.as_ptr()) != 0 }
}

/// Fill `out` with this process's executable path. A null module handle asks
/// for the image the process was started from, which is what `Path::exe()`
/// means.
pub(in crate::fs_shims) fn current_exe(out: &mut CPath) -> Result<(), PathRefusal> {
    let mut wide = WidePath::empty();
    let (buf, cap) = wide.as_out();
    // SAFETY: `buf` is a live array of `cap` units, and a null module handle
    // is this process's own image.
    let units = unsafe { ffi::GetModuleFileNameW(ptr::null_mut(), buf, cap) } as usize;
    // A short buffer truncates and reports exactly `cap`; `written` rejects
    // that count, so a truncated path is refused rather than returned.
    fill_from_units(out, &wide, units)
}
