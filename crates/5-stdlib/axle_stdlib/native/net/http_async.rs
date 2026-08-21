//! Async HTTP natives — `std/net` surface.
//!
//! `HttpClient.getAsync` and `HttpClient.postAsync` offload the full HTTP
//! round-trip to a worker thread and return an awaitable `Future<string>`
//! handle. Errors are raised on the consuming thread when the future is
//! awaited, matching the behaviour of the sync `get` / `post` twins in
//! `http.rs`.

#![allow(clippy::not_unsafe_ptr_arg_deref)]

use axle_common::lang::exception_name;
use axle_runtime::coro::{register_offload, OffloadOutcome};
use axle_runtime::marshal::{AxleException, AxleString};
use axle_stdlib_macros::axle_native;

/// Wrap a `String` result as an `i64` offload outcome (the string pointer
/// rides the future payload; ownership transfers to the awaiting thread).
///
/// `ok_string`, not `ok`: the buffer is owned, and an `await` is only one of
/// the two ways this future ends. A `.timeout(ms)` that expires cancels it
/// instead, and then nothing transfers — the outcome has to say how to free
/// what it is carrying.
fn string_outcome(s: String) -> OffloadOutcome {
    OffloadOutcome::ok_string(AxleString::from_rust(s).into_raw_i64())
}

/// `HttpClient.getAsync(url) : Future<string>` — full GET round-trip on a
/// worker thread.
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

/// `HttpClient.postAsync(url, body) : Future<string>` — full POST round-trip
/// on a worker thread.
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
