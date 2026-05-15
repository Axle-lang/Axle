//! `runtime/console` — stdin / stdout / stderr.
//!
//! `class Console` has no per-instance state — every method
//! acts on the process-wide stdio handles. Lives in
//! `axle_runtime` because the stdio facility is part of the OS
//! interface (alongside the throw bridge, mutex primitives and
//! thread shims) rather than a user-state-bearing library.

#![allow(clippy::not_unsafe_ptr_arg_deref)]

use crate::marshal::{AxleException, AxleString};
use axle_hir::stdlib_metadata::exception_class_name;
use axle_stdlib_macros::axle_native;
use std::io::{BufRead, Write};

/// `Console` carries no per-instance state — `new Console()`
/// returns a sentinel handle that the methods ignore.
#[axle_native]
fn __axle_runtime_console_Console_new() -> i64 {
    0
}

// ─── stdout ─────────────────────────────────────────────────

#[axle_native]
fn __axle_runtime_console_Console_print(_handle: i64, s: AxleString) {
    let mut out = std::io::stdout().lock();
    let _ = out.write_all(s.as_str().as_bytes());
    let _ = out.flush();
}

#[axle_native]
fn __axle_runtime_console_Console_println(_handle: i64, s: AxleString) {
    let mut out = std::io::stdout().lock();
    let _ = out.write_all(s.as_str().as_bytes());
    let _ = out.write_all(b"\n");
}

#[axle_native]
fn __axle_runtime_console_Console_printI32(_handle: i64, v: i32) {
    let mut out = std::io::stdout().lock();
    let _ = write!(out, "{}", v);
}

#[axle_native]
fn __axle_runtime_console_Console_printlnI32(_handle: i64, v: i32) {
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{}", v);
}

#[axle_native]
fn __axle_runtime_console_Console_printI64(_handle: i64, v: i64) {
    let mut out = std::io::stdout().lock();
    let _ = write!(out, "{}", v);
}

#[axle_native]
fn __axle_runtime_console_Console_printlnI64(_handle: i64, v: i64) {
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{}", v);
}

#[axle_native]
fn __axle_runtime_console_Console_printF64(_handle: i64, v: f64) {
    let mut out = std::io::stdout().lock();
    let _ = write!(out, "{}", v);
}

#[axle_native]
fn __axle_runtime_console_Console_printlnF64(_handle: i64, v: f64) {
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{}", v);
}

#[axle_native]
fn __axle_runtime_console_Console_printBool(_handle: i64, v: bool) {
    let mut out = std::io::stdout().lock();
    let _ = out.write_all(if v { b"true" } else { b"false" });
}

#[axle_native]
fn __axle_runtime_console_Console_printlnBool(_handle: i64, v: bool) {
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{}", if v { "true" } else { "false" });
}

// ─── stderr ─────────────────────────────────────────────────

#[axle_native]
fn __axle_runtime_console_Console_error(_handle: i64, s: AxleString) {
    let mut err = std::io::stderr().lock();
    let _ = err.write_all(s.as_str().as_bytes());
}

#[axle_native]
fn __axle_runtime_console_Console_errorln(_handle: i64, s: AxleString) {
    let mut err = std::io::stderr().lock();
    let _ = err.write_all(s.as_str().as_bytes());
    let _ = err.write_all(b"\n");
}

// ─── stdin ──────────────────────────────────────────────────

#[axle_native]
fn __axle_runtime_console_Console_readLine(_handle: i64) -> AxleString {
    let mut line = String::new();
    let stdin = std::io::stdin();
    let mut h = stdin.lock();
    match h.read_line(&mut line) {
        Ok(_) => {
            // Strip a trailing \n / \r\n — callers expect a chomped
            // line, matching the buffered-reader.
            if line.ends_with('\n') {
                line.pop();
                if line.ends_with('\r') {
                    line.pop();
                }
            }
            AxleString::from_rust(line)
        }
        Err(_) => AxleString::empty(),
    }
}

#[axle_native]
fn __axle_runtime_console_Console_readI64(handle: i64, _err: *mut AxleException) -> i64 {
    let line = __axle_runtime_console_Console_readLine(handle);
    match line.as_str().trim().parse::<i64>() {
        Ok(v) => v,
        Err(e) => {
            // `_err` is unused — codegen omits the out-param.
            // Propagation flows through `AxleException::raise` →
            // `axle_native_throw`.
            AxleException::raise(
                exception_class_name::PARSE_EXCEPTION,
                &format!("Console.readI64({:?}): {}", line.as_str(), e),
            );
            0
        }
    }
}

#[axle_native]
fn __axle_runtime_console_Console_flush(_handle: i64) {
    let _ = std::io::stdout().lock().flush();
}
