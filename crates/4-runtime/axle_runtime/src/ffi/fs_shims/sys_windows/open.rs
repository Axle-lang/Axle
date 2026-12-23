//! Opening a file by the name the user typed.
//!
//! `fopen` is the narrow entry point: it renders its argument through the
//! process ANSI code page, so a name carrying anything outside that page
//! addresses the wrong file or none at all. `_wfopen` is the wide one, and it
//! takes the same verbatim form [`WidePath`] already produces for the Win32
//! calls — so a path past `MAX_PATH` opens here too.
//!
//! That contract counts a **directory** in the read mode as a refusal, which
//! the C library does not promise on its own ([`refuse_directory`]).
//!
//! Exit: the `FILE*` the C library's own `fread` / `fwrite` / `fclose` take,
//! or null.

use core::ffi::c_void;
use core::ptr;

use super::ffi::{self, ByHandleFileInformation, FILE_ATTRIBUTE_DIRECTORY, INVALID_HANDLE_VALUE};
use super::wide::WidePath;
use crate::fs_shims::path::CPath;
use crate::fs_shims::OpenMode;

/// The mode strings, as `_wfopen` takes them: NUL-terminated UTF-16. ISO C
/// modes are ASCII, so each unit is its own byte.
const MODE_READ: [u16; 3] = [b'r' as u16, b'b' as u16, 0];
const MODE_WRITE: [u16; 3] = [b'w' as u16, b'b' as u16, 0];
const MODE_APPEND: [u16; 3] = [b'a' as u16, b'b' as u16, 0];
const MODE_UPDATE: [u16; 4] = [b'r' as u16, b'+' as u16, b'b' as u16, 0];
const MODE_RECREATE: [u16; 4] = [b'w' as u16, b'+' as u16, b'b' as u16, 0];

extern "C" {
    /// The C standard library's `fopen` over a wide name. Same `FILE*`, same
    /// CRT — the stream this answers is the one `fclose` closes.
    fn _wfopen(path: *const u16, mode: *const u16) -> *mut c_void;
    /// The CRT descriptor a stream is registered under.
    fn _fileno(stream: *mut c_void) -> i32;
    /// The kernel object behind a CRT descriptor, or `-1` when the descriptor
    /// names none.
    fn _get_osfhandle(fd: i32) -> isize;
}

/// Open `path` in `mode`, or null when the platform refused it.
#[inline(never)]
pub(in crate::fs_shims) fn open_file(path: &CPath, mode: OpenMode) -> *mut c_void {
    let Some(wide) = WidePath::for_win32(path.as_bytes(), &[]) else {
        return ptr::null_mut();
    };
    let spelling: &[u16] = match mode {
        OpenMode::Read => &MODE_READ,
        OpenMode::Write => &MODE_WRITE,
        OpenMode::Append => &MODE_APPEND,
        OpenMode::Update => &MODE_UPDATE,
        OpenMode::Recreate => &MODE_RECREATE,
    };
    // SAFETY: both arguments are NUL-terminated UTF-16 buffers live across
    // the call — `wide` owns its own, and the mode is a `const` in this
    // module. A null return is the documented failure and is passed on.
    let stream = unsafe { _wfopen(wide.as_ptr(), spelling.as_ptr()) };

    match mode {
        // The read mode is the one a CRT may answer a directory with a stream
        // to. A mode that writes is refused by the open itself — it inherits
        // `EISDIR` — so a non-null stream there is already a file, and asking
        // would spend a syscall to learn nothing.
        OpenMode::Read => refuse_directory(stream),
        OpenMode::Write | OpenMode::Append | OpenMode::Update | OpenMode::Recreate => stream,
    }
}

/// Whether the live `stream` reads a file on a disk.
pub(in crate::fs_shims) fn is_regular_file(stream: *mut c_void) -> bool {
    /// `GetFileType`'s answer for a file on a disk; a pipe and a console have
    /// their own.
    const FILE_TYPE_DISK: u32 = 1;

    // SAFETY: `stream` is a live `FILE*`, so the CRT answers its descriptor and
    // the object behind it; an object that is none is the invalid handle, whose
    // type the system answers as unknown.
    unsafe { ffi::GetFileType(_get_osfhandle(_fileno(stream)) as ffi::Handle) == FILE_TYPE_DISK }
}

/// Null when `stream` holds a directory, so no caller is handed one dressed as
/// an open file.
///
/// Which entry point answers a directory with a stream is one CRT's business,
/// and this seam refuses one on every platform either way: the refusal is its
/// own, taken by asking the kind of the object it just opened. The **handle**
/// is what gets asked, not the path — it describes the object actually opened,
/// so a name swapped between the query and the open cannot make the two
/// disagree.
///
/// A stream whose kind cannot be read is passed through — refusing it would
/// turn a failed query into a file that cannot be opened at all.
fn refuse_directory(stream: *mut c_void) -> *mut c_void {
    if stream.is_null() {
        return stream;
    }
    // SAFETY: `stream` is the `FILE*` `_wfopen` just returned and is live, so
    // the CRT answers both the descriptor and the object behind it. The object
    // belongs to the stream and is deliberately not closed here — only the
    // stream is, and only when it turns out to be a directory.
    let handle = unsafe { _get_osfhandle(_fileno(stream)) } as ffi::Handle;
    if handle == INVALID_HANDLE_VALUE {
        return stream;
    }
    let mut info = ByHandleFileInformation::default();
    // SAFETY: `handle` is the live object behind `stream`; `info` is a live
    // `BY_HANDLE_FILE_INFORMATION` the call only writes.
    let ok = unsafe { ffi::GetFileInformationByHandle(handle, &mut info) };
    if ok == 0 || info.attributes & FILE_ATTRIBUTE_DIRECTORY == 0 {
        return stream;
    }
    // SAFETY: `stream` is the `FILE*` `_wfopen` returned and nothing else
    // holds it — it is closed precisely so it is never handed on.
    unsafe { libc::fclose(stream.cast()) };
    ptr::null_mut()
}
