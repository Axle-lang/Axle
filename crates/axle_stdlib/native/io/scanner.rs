//! Stdin scanner — line-buffered `BufReader<Stdin>` exposed to
//! Axle as `Scanner`.
//!
//! The Mutex guards concurrent reads on the same Scanner handle;
//! stdin itself also locks internally, so contention is a non-issue
//! in practice.

#![allow(clippy::not_unsafe_ptr_arg_deref)]

use std::io::{BufRead, BufReader};
use std::sync::Mutex;

use axle_common::lang::exception_name as exception_class_name;
use axle_runtime::marshal::{AxleException, AxleString};
use axle_stdlib_macros::axle_native;

use crate::native::errors::{AxleError, AxleResult};
use crate::native::handles;

pub struct ScannerHandle(pub Mutex<BufReader<std::io::Stdin>>);

fn scanner_read_line(handle: i64) -> Option<AxleResult<Option<String>>> {
    handles::with::<ScannerHandle, AxleResult<Option<String>>>(handle, |sh| {
        let mut buf = String::new();
        let mut guard =
            sh.0.lock()
                .map_err(|_| AxleError::Io(std::io::Error::other("Scanner mutex poisoned")))?;
        let n = guard.read_line(&mut buf)?;
        if n == 0 {
            return Ok(None);
        }
        // Strip trailing `\r?\n` so callers don't have to.
        while buf.ends_with('\n') || buf.ends_with('\r') {
            buf.pop();
        }
        Ok(Some(buf))
    })
}

#[axle_native]
fn __axle_stdlib_io_Scanner_new() -> i64 {
    handles::register(ScannerHandle(Mutex::new(BufReader::new(std::io::stdin()))))
}

#[axle_native]
fn __axle_stdlib_io_Scanner_nextLine(handle: i64, _err: *mut AxleException) -> AxleString {
    match scanner_read_line(handle) {
        Some(Ok(Some(s))) => AxleString::from_rust(s),
        // EOF — surface as empty string to keep the Axle-visible
        // `string` return type non-null.
        Some(Ok(None)) => AxleString::empty(),
        Some(Err(e)) => {
            AxleException::io_exception(&e.to_string());
            AxleString::empty()
        }
        None => {
            AxleException::io_exception("invalid Scanner handle");
            AxleString::empty()
        }
    }
}

#[axle_native]
fn __axle_stdlib_io_Scanner_nextI32(handle: i64, _err: *mut AxleException) -> i32 {
    match scanner_read_line(handle) {
        Some(Ok(Some(s))) => match s.trim().parse::<i32>() {
            Ok(v) => v,
            Err(_) => {
                AxleException::raise(
                    exception_class_name::PARSE_EXCEPTION,
                    &format!("Scanner.nextI32: cannot parse `{}` as i32", s.trim()),
                );
                0
            }
        },
        Some(Ok(None)) => {
            AxleException::io_exception("Scanner.nextI32: EOF");
            0
        }
        Some(Err(e)) => {
            AxleException::io_exception(&e.to_string());
            0
        }
        None => {
            AxleException::io_exception("invalid Scanner handle");
            0
        }
    }
}

#[axle_native]
fn __axle_stdlib_io_Scanner_nextI64(handle: i64, _err: *mut AxleException) -> i64 {
    match scanner_read_line(handle) {
        Some(Ok(Some(s))) => match s.trim().parse::<i64>() {
            Ok(v) => v,
            Err(_) => {
                AxleException::raise(
                    exception_class_name::PARSE_EXCEPTION,
                    &format!("Scanner.nextI64: cannot parse `{}` as i64", s.trim()),
                );
                0
            }
        },
        Some(Ok(None)) => {
            AxleException::io_exception("Scanner.nextI64: EOF");
            0
        }
        Some(Err(e)) => {
            AxleException::io_exception(&e.to_string());
            0
        }
        None => {
            AxleException::io_exception("invalid Scanner handle");
            0
        }
    }
}

#[axle_native]
fn __axle_stdlib_io_Scanner_nextF64(handle: i64, _err: *mut AxleException) -> f64 {
    match scanner_read_line(handle) {
        Some(Ok(Some(s))) => match s.trim().parse::<f64>() {
            Ok(v) => v,
            Err(_) => {
                AxleException::raise(
                    exception_class_name::PARSE_EXCEPTION,
                    &format!("Scanner.nextF64: cannot parse `{}` as f64", s.trim()),
                );
                0.0
            }
        },
        Some(Ok(None)) => {
            AxleException::io_exception("Scanner.nextF64: EOF");
            0.0
        }
        Some(Err(e)) => {
            AxleException::io_exception(&e.to_string());
            0.0
        }
        None => {
            AxleException::io_exception("invalid Scanner handle");
            0.0
        }
    }
}

#[axle_native]
fn __axle_stdlib_io_Scanner_hasNextLine(handle: i64) -> bool {
    // `BufRead::fill_buf` returns the buffered slice without
    // consuming it — non-empty means at least one byte (and so
    // at least a possibly-empty line) is available.
    handles::with::<ScannerHandle, bool>(handle, |sh| {
        let mut guard = match sh.0.lock() {
            Ok(g) => g,
            Err(_) => return false,
        };
        match guard.fill_buf() {
            Ok(b) => !b.is_empty(),
            Err(_) => false,
        }
    })
    .unwrap_or(false)
}

#[axle_native]
fn __axle_stdlib_io_Scanner_close(handle: i64, _err: *mut AxleException) {
    handles::release::<ScannerHandle>(handle);
}
