#![allow(clippy::not_unsafe_ptr_arg_deref)]
//! Portable filesystem shims for `std/path` — the OS-divergent
//! operations (`stat`-kind probing, mtime, directory creation,
//! recursive removal, cwd / exe discovery) that ISO C stdio cannot
//! express and whose POSIX names diverge per platform. Each function
//! is an `extern "C"` symbol bound from
//! `axle_stdlib/axle/ffi/runtime.axle` via `@link_name`; the Axle side
//! passes paths as NUL-terminated `i8*` and reads results as plain
//! integers (status code 0 = success, or a length / -1 for the
//! buffer-out pair).

use std::ffi::CStr;
use std::os::raw::c_char;
use std::path::{Path, PathBuf};

/// Decode a NUL-terminated C path into a `PathBuf` (UTF-8, lossy).
/// `None` when the pointer is null.
fn decode_path(path: *const c_char) -> Option<PathBuf> {
    if path.is_null() {
        return None;
    }
    // SAFETY: non-null per the guard above; the Axle side marshals
    // `string` arguments as valid NUL-terminated buffers.
    Some(PathBuf::from(
        unsafe { CStr::from_ptr(path) }.to_string_lossy().as_ref(),
    ))
}

/// Copy `s` into the caller-provided `buf` of capacity `cap` bytes.
/// Returns the byte length written, or -1 when `buf` is null or `s`
/// does not fit. No NUL terminator is appended — the caller pairs the
/// returned length with the bytes.
fn write_out_buffer(buf: *mut c_char, cap: i64, s: &str) -> i64 {
    let bytes = s.as_bytes();
    if buf.is_null() || (bytes.len() as i64) > cap {
        return -1;
    }
    // SAFETY: `buf` is non-null and the caller guarantees `cap`
    // writable bytes; the fit check above bounds the copy.
    unsafe {
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), buf as *mut u8, bytes.len());
    }
    bytes.len() as i64
}

/// What exists at `path`: 0 = nothing (or query failure), 1 = regular
/// file, 2 = directory. Symlinks are followed (`std::fs::metadata`),
/// and non-file non-directory entries (sockets, devices) report 0.
#[no_mangle]
pub extern "C" fn axle_rt_path_kind(path: *const c_char) -> i32 {
    let Some(p) = decode_path(path) else { return 0 };
    match std::fs::metadata(&p) {
        Ok(m) if m.is_file() => 1,
        Ok(m) if m.is_dir() => 2,
        _ => 0,
    }
}

/// Last-modification time of `path` as milliseconds since the Unix
/// epoch, or -1 when the path cannot be stat-ed.
#[no_mangle]
pub extern "C" fn axle_rt_path_mtime_ms(path: *const c_char) -> i64 {
    let Some(p) = decode_path(path) else {
        return -1;
    };
    let mtime = std::fs::metadata(&p).and_then(|m| m.modified());
    match mtime {
        Ok(t) => t
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0),
        Err(_) => -1,
    }
}

/// Create the directory at `path`; the parent must already exist.
/// Returns 0 on success, non-zero on failure.
#[no_mangle]
pub extern "C" fn axle_rt_mkdir(path: *const c_char) -> i32 {
    let Some(p) = decode_path(path) else { return 1 };
    i32::from(std::fs::create_dir(&p).is_err())
}

/// Create the directory at `path` and every missing ancestor.
/// Returns 0 on success, non-zero on failure.
#[no_mangle]
pub extern "C" fn axle_rt_mkdirs(path: *const c_char) -> i32 {
    let Some(p) = decode_path(path) else { return 1 };
    i32::from(std::fs::create_dir_all(&p).is_err())
}

/// Remove `path`: a directory is removed recursively, anything else
/// as a single file. Returns 0 on success, non-zero on failure
/// (including a missing path).
#[no_mangle]
pub extern "C" fn axle_rt_remove_recursive(path: *const c_char) -> i32 {
    let Some(p) = decode_path(path) else { return 1 };
    let result = if p.is_dir() {
        std::fs::remove_dir_all(&p)
    } else {
        std::fs::remove_file(&p)
    };
    i32::from(result.is_err())
}

/// Render an OS-supplied path into the caller's out-buffer.
fn path_into_buffer(buf: *mut c_char, cap: i64, p: &Path) -> i64 {
    write_out_buffer(buf, cap, p.to_string_lossy().as_ref())
}

/// Write the current working directory into `buf` (capacity `cap`
/// bytes, no NUL). Returns the byte length, or -1 when the query
/// fails or the path does not fit.
#[no_mangle]
pub extern "C" fn axle_rt_getcwd(buf: *mut c_char, cap: i64) -> i64 {
    match std::env::current_dir() {
        Ok(p) => path_into_buffer(buf, cap, &p),
        Err(_) => -1,
    }
}

/// Write the running executable's path into `buf` (capacity `cap`
/// bytes, no NUL). Returns the byte length, or -1 when the OS refuses
/// to disclose it or the path does not fit.
#[no_mangle]
pub extern "C" fn axle_rt_exe_path(buf: *mut c_char, cap: i64) -> i64 {
    match std::env::current_exe() {
        Ok(p) => path_into_buffer(buf, cap, &p),
        Err(_) => -1,
    }
}
