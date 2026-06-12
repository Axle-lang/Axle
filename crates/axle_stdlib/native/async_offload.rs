//! Blocking-IO offload natives — the libuv-style worker side of the
//! event loop.
//!
//! Regular files, DNS lookups and full HTTP round-trips have no
//! readiness fd `poll(2)` can subscribe to, so each call here runs
//! the blocking operation on a dedicated worker thread and registers
//! an awaitable handle with the runtime
//! ([`axle_runtime::coro::register_offload`]). An error outcome is
//! raised on the CONSUMING thread when the future is awaited —
//! `try { await … } catch` behaves exactly like the sync verbs.
//!
//! Surface:
//!
//! ```text
//!   std/io   readFileAsync(path)        : Future<string>
//!   std/io   writeFileAsync(path, data) : Future<void>
//!   net      HttpClient.getAsync(url)         : Future<string>
//!   net      HttpClient.postAsync(url, body)  : Future<string>
//! ```
//!
//! (`dnsResolveAsync` lives in `net/dns.rs` next to its sync twin —
//! the build tripwire maps each module's natives to its file.)

#![allow(clippy::not_unsafe_ptr_arg_deref)]

use axle_common::lang::exception_name;
use axle_runtime::coro::{register_offload, OffloadOutcome};
use axle_runtime::marshal::{AxleException, AxleString};
use axle_stdlib_macros::axle_native;

/// Wrap a `String` result as an offload outcome (the string pointer
/// rides the i64 future payload).
pub(crate) fn string_outcome(s: String) -> OffloadOutcome {
    OffloadOutcome::ok(AxleString::from_rust(s).into_raw_i64())
}

/// `readFileAsync(path) : Future<string>` — whole-file read on a
/// worker thread.
#[axle_native]
fn __axle_stdlib_io_readFileAsync(path: AxleString, _err: *mut AxleException) -> i64 {
    let path = path.as_str().to_string();
    register_offload(move || match std::fs::read_to_string(&path) {
        Ok(content) => string_outcome(content),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => OffloadOutcome::err(
            exception_name::FILE_NOT_FOUND,
            format!("readFileAsync: file not found: {}", path),
        ),
        Err(e) => OffloadOutcome::err(
            exception_name::IO_EXCEPTION,
            format!("readFileAsync({}): {}", path, e),
        ),
    })
}

/// `writeFileAsync(path, data) : Future<void>` — whole-file write on
/// a worker thread (creates or truncates).
#[axle_native]
fn __axle_stdlib_io_writeFileAsync(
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
            format!("writeFileAsync({}): {}", path, e),
        ),
    })
}

/// `HttpClient.getAsync(url) : Future<string>` — full GET round-trip
/// on a worker thread.
#[axle_native]
fn __axle_stdlib_net_HttpClient_getAsync(url: AxleString, _err: *mut AxleException) -> i64 {
    let url = url.as_str().to_string();
    register_offload(
        move || match crate::native::net::http::HttpClient::get(&url) {
            Ok(body) => string_outcome(body),
            Err(e) => OffloadOutcome::err(
                exception_name::IO_EXCEPTION,
                format!("getAsync({}): {}", url, e),
            ),
        },
    )
}

/// `HttpClient.postAsync(url, body) : Future<string>` — full POST
/// round-trip on a worker thread.
#[axle_native]
fn __axle_stdlib_net_HttpClient_postAsync(
    url: AxleString,
    body: AxleString,
    _err: *mut AxleException,
) -> i64 {
    let url = url.as_str().to_string();
    let body = body.as_str().to_string();
    register_offload(
        move || match crate::native::net::http::HttpClient::post(&url, &body) {
            Ok(text) => string_outcome(text),
            Err(e) => OffloadOutcome::err(
                exception_name::IO_EXCEPTION,
                format!("postAsync({}): {}", url, e),
            ),
        },
    )
}
