//! Layer: L3 — Infrastructure — concrete implementations and driver-shared tools.
//! Depends on: nothing in the workspace — a leaf over `rustls`, which is what
//! lets the linker keep it out of a program that speaks only `http://`.
//! TLS for `https://` — the byte stream `std::net`'s HTTP client asks for
//! when the scheme is secure.
//!
//! A separate crate on purpose. A staticlib bundles one object per crate
//! and the linker includes objects, not functions, so a program that never
//! names an `__axle_tls_*` symbol links none of this. Keeping the shim in
//! `axle_stdlib` would have put the whole TLS stack in the object every
//! program already pulls.
//!
//! The connection is owned here, end to end: this crate opens the TCP
//! socket itself rather than borrowing one from `axle_stdlib`'s handle
//! registry, so the two never have to agree on who closes what.
//!
//! No exception is raised from Rust. Every entry point answers a code and
//! parks a message; the Axle side reads both and throws. That keeps this
//! crate free of `axle_runtime`, which is what lets it stay a leaf.

#![deny(unsafe_op_in_unsafe_fn)]

mod error;
mod handles;
mod stream;

pub use error::last_error_into;

use std::ffi::CStr;
use std::os::raw::c_char;
use std::slice;

use error::{clear_error, set_error};

/// Answered by every entry point that cannot do its work. Distinct from a
/// zero-length read, which is a clean end of stream.
const TLS_ERROR: i32 = -1;

/// Open a TLS connection to `host:port` and answer its handle, or `0`.
///
/// `timeout_millis` bounds the connect and every later read and write; `0`
/// leaves the OS default, which is to wait forever.
///
/// # Safety
/// `host` must be a NUL-terminated C string valid for this call.
#[no_mangle]
pub unsafe extern "C" fn __axle_tls_connect(
    host: *const c_char,
    port: i32,
    timeout_millis: i32,
) -> i64 {
    clear_error();
    if host.is_null() {
        set_error("tls connect: no host");
        return 0;
    }
    // SAFETY: the caller guarantees a NUL-terminated string.
    let host = match unsafe { CStr::from_ptr(host) }.to_str() {
        Ok(h) => h,
        Err(_) => {
            set_error("tls connect: host is not valid UTF-8");
            return 0;
        }
    };
    match stream::TlsStream::connect(host, port as u16, timeout_millis) {
        Ok(s) => handles::register(s),
        Err(e) => {
            set_error(&e);
            0
        }
    }
}

/// Read up to `max` decrypted bytes. `0` is end of stream, `-1` an error.
///
/// # Safety
/// `buf` must be writable for `max` bytes.
#[no_mangle]
pub unsafe extern "C" fn __axle_tls_read(handle: i64, buf: *mut u8, max: i32) -> i32 {
    clear_error();
    if buf.is_null() || max <= 0 {
        return 0;
    }
    // SAFETY: the caller guarantees `max` writable bytes at `buf`.
    let out = unsafe { slice::from_raw_parts_mut(buf, max as usize) };
    match handles::with(handle, |s| s.read(out)) {
        Some(Ok(n)) => n as i32,
        Some(Err(e)) => {
            set_error(&e);
            TLS_ERROR
        }
        None => {
            set_error("tls read: unknown handle");
            TLS_ERROR
        }
    }
}

/// Encrypt and send `len` bytes, answering how many were taken or `-1`.
///
/// # Safety
/// `buf` must be readable for `len` bytes.
#[no_mangle]
pub unsafe extern "C" fn __axle_tls_write(handle: i64, buf: *const u8, len: i32) -> i32 {
    clear_error();
    if buf.is_null() || len <= 0 {
        return 0;
    }
    // SAFETY: the caller guarantees `len` readable bytes at `buf`.
    let data = unsafe { slice::from_raw_parts(buf, len as usize) };
    match handles::with(handle, |s| s.write(data)) {
        Some(Ok(n)) => n as i32,
        Some(Err(e)) => {
            set_error(&e);
            TLS_ERROR
        }
        None => {
            set_error("tls write: unknown handle");
            TLS_ERROR
        }
    }
}

/// Send the close-notify alert and release the handle. Closing an unknown
/// handle is not an error — the registry may already have dropped it.
#[no_mangle]
pub extern "C" fn __axle_tls_close(handle: i64) {
    handles::with(handle, |s| {
        s.shutdown();
        Ok(0)
    });
    handles::release(handle);
}

/// Copy the last error of the calling thread into `buf`, answering its
/// byte length. Truncated to `max`, never NUL-terminated — the caller has
/// the length.
///
/// # Safety
/// `buf` must be writable for `max` bytes.
#[no_mangle]
pub unsafe extern "C" fn __axle_tls_last_error(buf: *mut u8, max: i32) -> i32 {
    if buf.is_null() || max <= 0 {
        return 0;
    }
    // SAFETY: the caller guarantees `max` writable bytes at `buf`.
    let out = unsafe { slice::from_raw_parts_mut(buf, max as usize) };
    last_error_into(out) as i32
}
