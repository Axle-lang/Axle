//! Opening a file for reading or writing.
//!
//! Plain `fopen`: a unix path is bytes and the C library takes them as they
//! are, so there is nothing to widen. The seam exists for the Windows half,
//! where the narrow entry point renders its argument through a code page —
//! and both halves answer through one door so the Axle side reads one
//! contract.
//!
//! That contract counts a **directory** in the read mode as a refusal, which
//! `fopen` alone does not ([`refuse_directory`]).
//!
//! Exit: the `FILE*` the C library's own `fread` / `fwrite` / `fclose` take,
//! or null.

use core::ffi::{c_char, c_void};
use core::mem::MaybeUninit;
use core::ptr;

use crate::fs_shims::path::CPath;
use crate::fs_shims::sys::kind_of;
use crate::fs_shims::{Kind, OpenMode};

/// Open `path` in `mode`, or null when the platform refused it.
pub(in crate::fs_shims) fn open_file(path: &CPath, mode: OpenMode) -> *mut c_void {
    let spelling: &[u8] = match mode {
        OpenMode::Read => b"rb\0",
        OpenMode::Write => b"wb\0",
        OpenMode::Append => b"ab\0",
        OpenMode::Update => b"r+b\0",
        OpenMode::Recreate => b"w+b\0",
    };
    // SAFETY: both arguments are NUL-terminated and live across the call —
    // `as_c_bytes` includes the terminator, and the mode is a literal in this
    // module. A null return is the documented failure and is passed on.
    let stream = unsafe {
        libc::fopen(
            path.as_c_bytes().as_ptr() as *const c_char,
            spelling.as_ptr() as *const c_char,
        )
    };

    let stream = match mode {
        // The read mode is the one `fopen` answers a directory with a stream
        // to. A mode that writes is refused by the open itself — it inherits
        // `EISDIR` — so a non-null stream there is already a file, and asking
        // would spend a syscall to learn nothing.
        OpenMode::Read => refuse_directory(stream),
        OpenMode::Write | OpenMode::Append | OpenMode::Update | OpenMode::Recreate => stream,
    };
    stream.cast()
}

/// Null when `stream` holds a directory, so no caller is handed one dressed as
/// an open file.
///
/// `fopen(path, "rb")` **succeeds** on a directory: the `EISDIR` a caller meets
/// arrives at the first `read`, so a caller reading a non-null stream as "a
/// file is there and can be read" is answered wrongly by a path that names no
/// file. The refusal belongs here, where "the platform refused" is decided.
///
/// The kind is asked of the **descriptor**, not of the path: it describes the
/// object that was actually opened, so a name swapped between a `stat` and the
/// open cannot make the two disagree, and one `fstat` on a descriptor already
/// open costs less than resolving the path a second time. A descriptor whose
/// kind cannot be read is passed through — refusing it would turn a failed
/// `fstat` into a file that cannot be opened at all.
fn refuse_directory(stream: *mut libc::FILE) -> *mut libc::FILE {
    if stream.is_null() {
        return stream;
    }
    if kind_behind(stream) != Some(Kind::Directory) {
        return stream;
    }
    // SAFETY: `stream` is the `FILE*` `fopen` returned and nothing else holds
    // it — it is closed precisely so it is never handed on.
    unsafe { libc::fclose(stream) };
    ptr::null_mut()
}

/// Whether the live `stream` reads a file on a disk.
pub(in crate::fs_shims) fn is_regular_file(stream: *mut c_void) -> bool {
    kind_behind(stream.cast()) == Some(Kind::File)
}

/// The kind of the object the live `stream` reads, `None` when the platform
/// refuses to say.
fn kind_behind(stream: *mut libc::FILE) -> Option<Kind> {
    let mut raw = MaybeUninit::<libc::stat>::uninit();
    // SAFETY: `stream` is a live `FILE*`, and `raw` a live `stat` the call only
    // writes.
    let rc = unsafe { libc::fstat(libc::fileno(stream), raw.as_mut_ptr()) };
    if rc != 0 {
        return None;
    }
    // SAFETY: a zero return means the kernel filled the whole struct.
    Some(kind_of(unsafe { &raw.assume_init() }))
}
