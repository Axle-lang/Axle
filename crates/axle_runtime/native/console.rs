//! `runtime/console` — stdin shims only.
//!
//! Every `class Console` method that has a libc primitive
//! (`print`, `println`, `error`, `errorln`, `flush`) is
//! implemented in pure Axle in `axle_runtime/axle/console.axle`
//! and resolves to the corresponding libc symbol at link time.
//! The Rust side only carries the two stdin shims that need
//! heap-allocated string handling (`AxleString::from_rust`) or
//! exception propagation — primitives that aren't comfortable
//! to express as `static fn` bodies in Axle today.

#![allow(clippy::not_unsafe_ptr_arg_deref)]

use crate::marshal::{AxleException, AxleString};
use axle_common::lang::exception_name as exception_class_name;
use axle_stdlib_macros::axle_native;
use std::io::BufRead;

// ─── stdin ──────────────────────────────────────────────────

#[axle_native]
fn __axle_runtime_console_Console_readLine() -> AxleString {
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
fn __axle_runtime_console_Console_readI64(_err: *mut AxleException) -> i64 {
    let line = __axle_runtime_console_Console_readLine();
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
