//! The portable `stdout` / `stderr` / `stdin` handle accessors.
//!
//! POSIX exports the bare `FILE*` globals, the MSVC CRT hides them behind
//! `__acrt_iob_func`, and Axle's `@link(symbol = …)` names one linkable symbol,
//! so the cross-platform shape cannot come from `.axle` source. Each accessor
//! is the one-symbol answer `console.axle` and `std/io` bind as an opaque `ptr`
//! for `fputs` / `fflush` / `fgets`; the spellings are pinned in
//! `axle_common::abi::runtime_ffi_symbol::libc_stream`.
//!
//! Entry: none. Exit: libc's own process-wide handle, never null.

/// `__acrt_iob_func` index of `stdin` — the CRT's `stdio.h` defines the three
/// handles as `__acrt_iob_func(0..=2)`.
#[cfg(windows)]
const CRT_STDIN_INDEX: u32 = 0;
/// `__acrt_iob_func` index of `stdout`.
#[cfg(windows)]
const CRT_STDOUT_INDEX: u32 = 1;
/// `__acrt_iob_func` index of `stderr`.
#[cfg(windows)]
const CRT_STDERR_INDEX: u32 = 2;

#[cfg(windows)]
extern "C" {
    fn __acrt_iob_func(idx: u32) -> *mut libc::FILE;
}

// The `libc` crate stopped re-declaring the POSIX globals, so they are
// declared here at the runtime boundary.
#[cfg(unix)]
extern "C" {
    static stdout: *mut libc::FILE;
    static stderr: *mut libc::FILE;
    static stdin: *mut libc::FILE;
}

/// Portable accessor for libc's `stdout` handle.
///
/// # Safety
/// The caller respects libc's threading rules when writing through the handle.
#[no_mangle]
pub unsafe extern "C" fn axle_libc_stdout() -> *mut libc::FILE {
    #[cfg(unix)]
    {
        stdout
    }
    #[cfg(windows)]
    {
        __acrt_iob_func(CRT_STDOUT_INDEX)
    }
}

/// Portable accessor for libc's `stderr` handle.
///
/// # Safety
/// The caller respects libc's threading rules when writing through the handle.
#[no_mangle]
pub unsafe extern "C" fn axle_libc_stderr() -> *mut libc::FILE {
    #[cfg(unix)]
    {
        stderr
    }
    #[cfg(windows)]
    {
        __acrt_iob_func(CRT_STDERR_INDEX)
    }
}

/// Portable accessor for libc's `stdin` handle.
///
/// # Safety
/// The caller respects libc's threading rules when reading through the handle.
#[no_mangle]
pub unsafe extern "C" fn axle_libc_stdin() -> *mut libc::FILE {
    #[cfg(unix)]
    {
        stdin
    }
    #[cfg(windows)]
    {
        __acrt_iob_func(CRT_STDIN_INDEX)
    }
}
