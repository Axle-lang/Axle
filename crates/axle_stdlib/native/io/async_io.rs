//! Async file-I/O natives — `File.readAsync` / `File.writeAsync`.
//!
//! Both are static methods on `class File` in `std/io`. Each offloads its
//! blocking syscall to a worker thread; errors are raised on the consuming
//! thread when the future is awaited.

#![allow(clippy::not_unsafe_ptr_arg_deref)]

use axle_common::lang::exception_name;
use axle_runtime::coro::{register_offload, OffloadOutcome};
use axle_runtime::marshal::{AxleException, AxleString};
use axle_stdlib_macros::axle_native;

/// Wrap a `String` result as an `i64` offload outcome (the string pointer
/// rides the future payload; ownership transfers to the awaiting thread).
fn string_outcome(s: String) -> OffloadOutcome {
    OffloadOutcome::ok(AxleString::from_rust(s).into_raw_i64())
}

/// `File.readAsync(path) : Future<string>` — whole-file read on a worker thread.
#[axle_native]
fn __axle_stdlib_io_File_readAsync(path: AxleString, _err: *mut AxleException) -> i64 {
    let path = path.as_str().to_string();
    register_offload(move || match std::fs::read_to_string(&path) {
        Ok(content) => string_outcome(content),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => OffloadOutcome::err(
            exception_name::FILE_NOT_FOUND,
            format!("File.readAsync: file not found: {}", path),
        ),
        Err(e) => OffloadOutcome::err(
            exception_name::IO_EXCEPTION,
            format!("File.readAsync({}): {}", path, e),
        ),
    })
}

/// `File.writeAsync(path, data) : Future<void>` — whole-file write on a worker
/// thread (creates or truncates).
#[axle_native]
fn __axle_stdlib_io_File_writeAsync(
    path: AxleString,
    data: AxleString,
    _err: *mut AxleException,
) -> i64 {
    let path = path.as_str().to_string();
    let data = data.as_str().to_string();
    register_offload(move || match std::fs::write(&path, data.as_bytes()) {
        Ok(()) => OffloadOutcome::ok(0),
        Err(e) => OffloadOutcome::err(
            exception_name::IO_EXCEPTION,
            format!("File.writeAsync({}): {}", path, e),
        ),
    })
}
