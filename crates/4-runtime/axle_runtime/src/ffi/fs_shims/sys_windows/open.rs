//! Opening a file by the name the user typed.
//!
//! `fopen` is the narrow entry point: it renders its argument through the
//! process ANSI code page, so a name carrying anything outside that page
//! addresses the wrong file or none at all. `_wfopen` is the wide one, and it
//! takes the same verbatim form [`WidePath`] already produces for the Win32
//! calls — so a path past `MAX_PATH` opens here too.
//!
//! Exit: the `FILE*` the C library's own `fread` / `fwrite` / `fclose` take,
//! or null — the refusal `fopen` already reports, so the Axle side reads one
//! contract.

use std::os::raw::c_void;
use std::ptr;

use super::wide::WidePath;
use crate::fs_shims::path::CPath;
use crate::fs_shims::OpenMode;

/// The mode strings, as `_wfopen` takes them: NUL-terminated UTF-16. ISO C
/// modes are ASCII, so each unit is its own byte.
const MODE_READ: [u16; 3] = [b'r' as u16, b'b' as u16, 0];
const MODE_WRITE: [u16; 3] = [b'w' as u16, b'b' as u16, 0];
const MODE_APPEND: [u16; 3] = [b'a' as u16, b'b' as u16, 0];

extern "C" {
    /// The C standard library's `fopen` over a wide name. Same `FILE*`, same
    /// CRT — the stream this answers is the one `fclose` closes.
    fn _wfopen(path: *const u16, mode: *const u16) -> *mut c_void;
}

/// Open `path` in `mode`, or null when the platform refused it.
#[inline(never)]
pub(in crate::fs_shims) fn open_file(path: &CPath, mode: OpenMode) -> *mut c_void {
    let Some(wide) = WidePath::for_win32(path.as_bytes(), &[]) else {
        return ptr::null_mut();
    };
    let spelling = match mode {
        OpenMode::Read => &MODE_READ,
        OpenMode::Write => &MODE_WRITE,
        OpenMode::Append => &MODE_APPEND,
    };
    // SAFETY: both arguments are NUL-terminated UTF-16 buffers live across
    // the call — `wide` owns its own, and the mode is a `const` in this
    // module. A null return is the documented failure and is passed on.
    unsafe { _wfopen(wide.as_ptr(), spelling.as_ptr()) }
}
