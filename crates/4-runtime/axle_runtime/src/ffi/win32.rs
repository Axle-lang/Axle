//! The kernel32 calls and constants that more than one Windows seam of this
//! crate names, declared once.
//!
//! Declared rather than taken from a binding crate, for the reason
//! [`crate::os_time`] gives. A call one seam alone needs stays in that seam;
//! what two share lives here, so they cannot disagree about a signature or a
//! sentinel.

use core::ffi::c_void;

// kernel32, already on every Axle program's link line.
extern "system" {
    /// Copy the value of environment variable `name` into `out` (`size` units,
    /// terminator included). Answers the characters written, or, when `out` is
    /// too small, the size needed including the terminator.
    pub(crate) fn GetEnvironmentVariableW(name: *const u16, out: *mut u16, size: u32) -> u32;
    /// Set (or, with a null `value`, remove) environment variable `name`.
    pub(crate) fn SetEnvironmentVariableW(name: *const u16, value: *const u16) -> i32;
    /// The calling thread's last-error code.
    pub(crate) fn GetLastError() -> u32;
    /// Overwrite the calling thread's last-error code.
    pub(crate) fn SetLastError(code: u32);
    /// Wait until `handle` is signalled, or `millis` elapse.
    pub(crate) fn WaitForSingleObject(handle: *mut c_void, millis: u32) -> u32;
    /// Release the caller's reference to a kernel object.
    pub(crate) fn CloseHandle(handle: *mut c_void) -> i32;
    /// The process's standard handle `which` names, or null / invalid.
    pub(crate) fn GetStdHandle(which: u32) -> *mut c_void;
    /// Write `len` bytes of `buffer` to `handle`, answering non-zero on success.
    pub(crate) fn WriteFile(
        handle: *mut c_void,
        buffer: *const u8,
        len: u32,
        written: *mut u32,
        overlapped: *mut c_void,
    ) -> i32;
}

/// The wait calls' "no deadline".
pub(crate) const INFINITE: u32 = u32::MAX;

/// `STD_ERROR_HANDLE`, `(DWORD)-12`.
pub(crate) const STD_ERROR_HANDLE: u32 = u32::MAX - 11;

/// `ERROR_ENVVAR_NOT_FOUND`. `GetEnvironmentVariableW` answers `0` both for an
/// unset variable and for one set to the empty string; only the last-error code
/// separates them.
pub(crate) const ERROR_ENVVAR_NOT_FOUND: u32 = 203;

/// The wait calls' failure answer, `WAIT_FAILED`: the handle was refused and
/// the wait did not happen.
pub(crate) const WAIT_FAILED: u32 = u32::MAX;

/// Write `bytes` to the process's error handle with no lock and no buffer.
///
/// A short or refused write is dropped: the caller is a path that is already
/// on its way to an abort, with nowhere left to report to.
pub(crate) fn write_stderr_unbuffered(bytes: &[u8]) {
    let len = u32::try_from(bytes.len()).unwrap_or(u32::MAX);
    let mut written = 0u32;
    // SAFETY: `GetStdHandle` takes a selector and returns a handle or null /
    // invalid, either of which `WriteFile` refuses without touching memory;
    // `bytes` is live for `len` bytes and `written` for the call.
    unsafe {
        let handle = GetStdHandle(STD_ERROR_HANDLE);
        WriteFile(
            handle,
            bytes.as_ptr(),
            len,
            &mut written,
            core::ptr::null_mut(),
        );
    }
}
