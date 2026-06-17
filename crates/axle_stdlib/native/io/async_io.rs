//! Async file-I/O natives — `FileInputStream.__readAsync` / `FileOutputStream.__writeAsync`.
//!
//! Both are instance methods on file stream classes in `std/io`. Each offloads its
//! blocking syscall to a worker thread; errors are raised on the consuming
//! thread when the future is awaited.
//!
//! Entry invariant: the file handle (i64) is an open libc `FILE*` pointer cast to i64.
//! The destination buffer address (readAsync) is a valid Axle array pointer.
//! Exit invariant: the offload thread completes and returns the result/error to the
//! awaiting thread via the task table.

#![allow(clippy::not_unsafe_ptr_arg_deref)]

use axle_common::lang::exception_name;
use axle_runtime::coro::{register_offload, OffloadOutcome};
use axle_runtime::marshal::AxleException;
use axle_stdlib_macros::axle_native;

/// `FileInputStream.__readAsync(handle, buf, n) : Future<i64>` — read up to n bytes
/// from an open file into a pre-allocated buffer on a worker thread.
///
/// # Parameters
/// - `file_handle`: libc `FILE*` cast to `i64` (0 if closed)
/// - `buf_addr`: raw pointer to destination buffer, cast to `i64`
/// - `n`: maximum bytes to read
///
/// # Return
/// A `Future<i64>` handle that resolves to the byte count read, or -1 at EOF.
/// Errors are raised on the consuming thread when awaited.
///
/// # Safety
/// The buffer at `buf_addr` must be valid and mutable for at least `n` bytes.
/// The file handle must reference an open FILE*.
#[axle_native]
fn __axle_stdlib_io_FileInputStream___readAsync(
    file_handle: i64,
    buf_addr: i64,
    n: i64,
    _err: *mut AxleException,
) -> i64 {
    register_offload(move || {
        // Validate inputs
        if file_handle == 0 {
            return OffloadOutcome::err(
                exception_name::IO_EXCEPTION,
                "FileInputStream.readAsync: stream closed".to_string(),
            );
        }
        if n <= 0 {
            return OffloadOutcome::ok(0);
        }

        // SAFETY: file_handle is a libc FILE* cast to i64 by the Axle runtime.
        // buf_addr is the start of a valid Axle array. We read directly into
        // the caller's buffer as per the API contract.
        unsafe {
            let file_ptr = file_handle as *mut libc::FILE;
            let buf_ptr = buf_addr as *mut u8;

            let got = libc::fread(buf_ptr as *mut libc::c_void, 1, n as usize, file_ptr);
            if got == 0 {
                // Check if we hit EOF or an error
                if libc::feof(file_ptr) != 0 {
                    OffloadOutcome::ok(-1)
                } else {
                    OffloadOutcome::err(
                        exception_name::IO_EXCEPTION,
                        "FileInputStream.readAsync: read error".to_string(),
                    )
                }
            } else {
                OffloadOutcome::ok(got as i64)
            }
        }
    })
}

/// `FileOutputStream.__writeAsync(handle, buf, offset, len) : Future<void>` —
/// write len bytes from a buffer to an open file on a worker thread.
///
/// # Parameters
/// - `file_handle`: libc `FILE*` cast to `i64` (0 if closed)
/// - `buf_addr`: raw pointer to source buffer, cast to `i64`
/// - `offset`: byte offset into the buffer where data starts
/// - `len`: number of bytes to write
///
/// # Return
/// A `Future<void>` handle that resolves when the write completes (result is 0).
/// Errors are raised on the consuming thread when awaited.
///
/// # Safety & Threading
/// The buffer is copied into an owned `Vec<u8>` before the offload thread starts,
/// so there is no concurrent access to the caller's buffer. The FILE* handle must
/// reference an open file.
#[axle_native]
fn __axle_stdlib_io_FileOutputStream___writeAsync(
    file_handle: i64,
    buf_addr: i64,
    offset: i64,
    len: i64,
    _err: *mut AxleException,
) -> i64 {
    // Copy buffer to owned Vec<u8> before spawning the offload thread.
    // This ensures thread safety — the offload thread never touches the
    // caller's buffer.
    let buf_data = if len > 0 {
        // SAFETY: buf_addr is the start of an Axle array; offset + len
        // must be within bounds. This slice creation happens on the calling
        // thread, so it is safe.
        unsafe {
            let src_ptr = (buf_addr + offset) as *const u8;
            let slice = std::slice::from_raw_parts(src_ptr, len as usize);
            slice.to_vec()
        }
    } else {
        Vec::new()
    };

    register_offload(move || {
        // Validate file handle
        if file_handle == 0 {
            return OffloadOutcome::err(
                exception_name::IO_EXCEPTION,
                "FileOutputStream.writeAsync: stream closed".to_string(),
            );
        }
        if buf_data.is_empty() {
            return OffloadOutcome::ok(0);
        }

        // SAFETY: file_handle is a libc FILE* cast to i64. buf_data is an
        // owned Vec, so it is valid for the entire lifetime of this closure.
        unsafe {
            let file_ptr = file_handle as *mut libc::FILE;
            let written = libc::fwrite(
                buf_data.as_ptr() as *const libc::c_void,
                1,
                buf_data.len(),
                file_ptr,
            );

            if written < buf_data.len() {
                OffloadOutcome::err(
                    exception_name::IO_EXCEPTION,
                    "FileOutputStream.writeAsync: partial write".to_string(),
                )
            } else {
                OffloadOutcome::ok(0)
            }
        }
    })
}
