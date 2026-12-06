//! Layer: L3 — Infrastructure — concrete implementations and driver-shared tools.
//! Depends on: nothing in the workspace — a leaf over `rustls`, which is what
//! lets the linker keep it out of a program that speaks only `http://`.
//!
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

use std::ffi::CStr;
use std::os::raw::c_char;
use std::slice;

pub use error::last_error_into;
use error::{clear_error, set_error};

/// Answered by every entry point that cannot do its work. Distinct from a
/// zero-length read, which is a clean end of stream.
const TLS_ERROR: i32 = -1;

/// Open a TLS connection to `host:port` and answer its handle, or `0`.
///
/// `timeout_millis` bounds the connect and every later read and write; zero
/// or negative leaves the OS default, which is to wait forever.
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
    match stream::TlsStream::connect(host, port, timeout_millis) {
        Ok(s) => handles::register(s),
        Err(e) => {
            set_error(&e);
            0
        }
    }
}

/// Read up to `max` decrypted bytes. `0` is end of stream, `-1` an error.
///
/// A null buffer or a non-positive `max` answers [`TLS_ERROR`]: `0` is end of
/// stream, and a caller must not end a body early on its own bad request.
///
/// # Safety
/// `buf` must be writable for `max` bytes.
#[no_mangle]
pub unsafe extern "C" fn __axle_tls_read(handle: i64, buf: *mut u8, max: i32) -> i32 {
    clear_error();
    if buf.is_null() || max <= 0 {
        set_error("tls read: null buffer or non-positive length");
        return TLS_ERROR;
    }
    // SAFETY: the caller guarantees `max` writable bytes at `buf`.
    let out = unsafe { slice::from_raw_parts_mut(buf, max as usize) };
    match handles::with(handle, |s| s.read(out)) {
        Ok(Ok(n)) => n as i32,
        Ok(Err(e)) => {
            set_error(&e);
            TLS_ERROR
        }
        Err(unavailable) => {
            set_error(&unavailable.describe("tls read"));
            TLS_ERROR
        }
    }
}

/// Encrypt and send `len` bytes, answering how many were taken or `-1`.
///
/// The write half answers an invalid argument the same way: never `0`, which a
/// caller reads as "took nothing" and loops on.
///
/// # Safety
/// `buf` must be readable for `len` bytes.
#[no_mangle]
pub unsafe extern "C" fn __axle_tls_write(handle: i64, buf: *const u8, len: i32) -> i32 {
    clear_error();
    if buf.is_null() || len <= 0 {
        set_error("tls write: null buffer or non-positive length");
        return TLS_ERROR;
    }
    // SAFETY: the caller guarantees `len` readable bytes at `buf`.
    let data = unsafe { slice::from_raw_parts(buf, len as usize) };
    match handles::with(handle, |s| s.write(data)) {
        Ok(Ok(n)) => n as i32,
        Ok(Err(e)) => {
            set_error(&e);
            TLS_ERROR
        }
        Err(unavailable) => {
            set_error(&unavailable.describe("tls write"));
            TLS_ERROR
        }
    }
}

/// Send the close-notify alert and release the handle. Closing an unknown
/// handle is not an error — the registry may already have dropped it.
#[no_mangle]
pub extern "C" fn __axle_tls_close(handle: i64) {
    // A handle that is unknown or poisoned has nothing to shut down; the
    // release below still drops whatever is filed under it.
    let _ = handles::with(handle, |s| {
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

#[cfg(test)]
mod tests {
    use std::ptr;

    use super::*;

    /// A bad argument is an error, not end of stream: `0` is what the Axle
    /// side reads as "the peer is done", so answering it here would end a body
    /// early on a mistake the caller made.
    #[test]
    fn test_tls_read_invalid_arguments_answer_error_not_end_of_stream() {
        let mut buf = [0u8; 4];
        // SAFETY: the null case never dereferences `buf`; the others pass a
        // live four-byte buffer for a length it can hold.
        unsafe {
            assert_eq!(__axle_tls_read(1, ptr::null_mut(), 4), TLS_ERROR);
            assert_eq!(__axle_tls_read(1, buf.as_mut_ptr(), 0), TLS_ERROR);
            assert_eq!(__axle_tls_read(1, buf.as_mut_ptr(), -1), TLS_ERROR);
        }
        let mut msg = [0u8; 64];
        assert!(last_error_into(&mut msg) > 0, "a reason is parked");
    }

    /// The write half answers the same way: `0` would read as "took nothing",
    /// which a caller loops on for ever.
    #[test]
    fn test_tls_write_invalid_arguments_answer_error_not_zero() {
        let buf = [0u8; 4];
        // SAFETY: the null case never reads; the others pass a live buffer.
        unsafe {
            assert_eq!(__axle_tls_write(1, ptr::null(), 4), TLS_ERROR);
            assert_eq!(__axle_tls_write(1, buf.as_ptr(), 0), TLS_ERROR);
            assert_eq!(__axle_tls_write(1, buf.as_ptr(), -1), TLS_ERROR);
        }
        let mut msg = [0u8; 64];
        assert!(last_error_into(&mut msg) > 0, "a reason is parked");
    }

    /// A port the surface could write but the OS cannot address is refused
    /// before a socket exists, instead of wrapping into another endpoint.
    #[test]
    fn test_tls_connect_refuses_an_unaddressable_port() {
        let host = std::ffi::CString::new("127.0.0.1").expect("no interior NUL");
        for port in [-1, 65536] {
            // SAFETY: `host` is a live NUL-terminated string for the call.
            let handle = unsafe { __axle_tls_connect(host.as_ptr(), port, 100) };
            assert_eq!(handle, 0, "port {port} must not open a connection");
            let mut msg = [0u8; 96];
            let n = last_error_into(&mut msg);
            let reason = std::str::from_utf8(&msg[..n]).unwrap_or("");
            assert!(reason.contains("outside"), "port {port}: {reason}");
        }
    }
}
