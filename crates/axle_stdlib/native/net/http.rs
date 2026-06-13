//! HTTP client + request/response classes.
//!
//! Built on `reqwest::blocking`. The class-pair (`HttpRequest`
//! holds the user-built request state; `HttpResponse` holds the
//! response materialised after a synchronous `HttpClient.send`)
//! mirrors the Axle-side API.

#![allow(clippy::not_unsafe_ptr_arg_deref)]

use std::sync::OnceLock;
use std::time::Duration;

use axle_common::lang::exception_name as exception_class_name;
use axle_runtime::marshal::{AxleException, AxleString};
use axle_stdlib_macros::axle_native;
use parking_lot::Mutex;

use crate::native::errors::{AxleError, AxleResult};
use crate::native::handles;

const HTTP_CLIENT_CLASS: &str = "HttpClient";

const DEFAULT_REQUEST_TIMEOUT_SECS: u64 = 30;

/// Shared client for the `HttpClient::{get,post,put,delete}` verb
/// shortcuts. Process-global so the connection pool and TLS
/// handshakes are reused across calls; a fresh client per call
/// also skipped the timeout configuration entirely.
fn shared_client() -> &'static reqwest::blocking::Client {
    static CLIENT: OnceLock<reqwest::blocking::Client> = OnceLock::new();
    CLIENT.get_or_init(|| {
        reqwest::blocking::Client::builder()
            .timeout(Duration::from_secs(DEFAULT_REQUEST_TIMEOUT_SECS))
            .build()
            .unwrap_or_else(|_| reqwest::blocking::Client::new())
    })
}

// ============================================================================
// HttpClient (stateless verb helpers)
// ============================================================================

/// Simple HTTP client
pub struct HttpClient;

impl HttpClient {
    /// GET request
    pub fn get(url: &str) -> AxleResult<String> {
        let resp = shared_client()
            .get(url)
            .send()
            .map_err(|e: reqwest::Error| AxleError::Network(e.to_string()))?;
        resp.text()
            .map_err(|e: reqwest::Error| AxleError::Network(e.to_string()))
    }

    /// POST request
    pub fn post(url: &str, body: &str) -> AxleResult<String> {
        let resp = shared_client()
            .post(url)
            .body(body.to_string())
            .send()
            .map_err(|e: reqwest::Error| AxleError::Network(e.to_string()))?;
        resp.text()
            .map_err(|e: reqwest::Error| AxleError::Network(e.to_string()))
    }

    /// PUT request
    pub fn put(url: &str, body: &str) -> AxleResult<String> {
        let resp = shared_client()
            .put(url)
            .body(body.to_string())
            .send()
            .map_err(|e: reqwest::Error| AxleError::Network(e.to_string()))?;
        resp.text()
            .map_err(|e: reqwest::Error| AxleError::Network(e.to_string()))
    }

    /// DELETE request
    pub fn delete(url: &str) -> AxleResult<String> {
        let resp = shared_client()
            .delete(url)
            .send()
            .map_err(|e: reqwest::Error| AxleError::Network(e.to_string()))?;
        resp.text()
            .map_err(|e: reqwest::Error| AxleError::Network(e.to_string()))
    }
}

// ============================================================================
// HttpRequest / HttpResponse state
// ============================================================================

/// Registry handle wrapping a mutable `HttpRequestState` behind a mutex
/// so the builder methods can be called from the handle-table's `with_mut`.
pub struct HttpRequestHandle(pub Mutex<HttpRequestState>);

/// Mutable builder state for an `HttpRequest` — URL, method, body, headers
/// and an optional timeout, accumulated by the Axle-side builder methods.
#[derive(Default)]
pub struct HttpRequestState {
    pub url: String,
    pub method: String,
    pub body: String,
    pub headers: Vec<(String, String)>,
    pub timeout_millis: Option<u64>,
}

/// Registry handle wrapping an immutable `HttpResponseState` produced by
/// executing the request. Read-only after construction.
pub struct HttpResponseHandle(pub HttpResponseState);

/// Immutable HTTP response: status code, body and response headers.
pub struct HttpResponseState {
    pub status: i32,
    pub body: String,
    pub headers: Vec<(String, String)>,
}

// ============================================================================
// FFI — HttpClient verb shortcuts
// ============================================================================

#[axle_native]
fn __axle_stdlib_net_HttpClient_new() -> i64 {
    handles::register(HttpClient)
}

fn do_http(handle: i64, op: impl FnOnce() -> AxleResult<String>) -> AxleString {
    if handles::with::<HttpClient, ()>(handle, |_| ()).is_none() {
        AxleException::raise(
            exception_class_name::IO_EXCEPTION,
            &handles::diag::invalid_handle_for(HTTP_CLIENT_CLASS),
        );
        return AxleString::empty();
    }
    match op() {
        Ok(body) => AxleString::from_rust(body),
        Err(e) => {
            AxleException::raise(exception_class_name::IO_EXCEPTION, &e.to_string());
            AxleString::empty()
        }
    }
}

#[axle_native]
fn __axle_stdlib_net_HttpClient_get(
    handle: i64,
    url: AxleString,
    _err: *mut AxleException,
) -> AxleString {
    let u = url.as_str().to_string();
    do_http(handle, move || HttpClient::get(&u))
}

#[axle_native]
fn __axle_stdlib_net_HttpClient_post(
    handle: i64,
    url: AxleString,
    body: AxleString,
    _err: *mut AxleException,
) -> AxleString {
    let u = url.as_str().to_string();
    let b = body.as_str().to_string();
    do_http(handle, move || HttpClient::post(&u, &b))
}

#[axle_native]
fn __axle_stdlib_net_HttpClient_put(
    handle: i64,
    url: AxleString,
    body: AxleString,
    _err: *mut AxleException,
) -> AxleString {
    let u = url.as_str().to_string();
    let b = body.as_str().to_string();
    do_http(handle, move || HttpClient::put(&u, &b))
}

#[axle_native]
fn __axle_stdlib_net_HttpClient_delete(
    handle: i64,
    url: AxleString,
    _err: *mut AxleException,
) -> AxleString {
    let u = url.as_str().to_string();
    do_http(handle, move || HttpClient::delete(&u))
}

// ============================================================================
// FFI — HttpRequest builder
// ============================================================================

#[axle_native]
fn __axle_stdlib_net_HttpRequest_new(url: AxleString) -> i64 {
    handles::register(HttpRequestHandle(Mutex::new(HttpRequestState {
        url: url.as_str().to_string(),
        method: "GET".to_string(),
        body: String::new(),
        headers: Vec::new(),
        timeout_millis: None,
    })))
}

fn req_apply<F: FnOnce(&mut HttpRequestState)>(handle: i64, f: F) {
    let _ = handles::with::<HttpRequestHandle, ()>(handle, |r| {
        f(&mut r.0.lock());
    });
}

#[axle_native]
fn __axle_stdlib_net_HttpRequest_setMethod(handle: i64, method: AxleString) -> i64 {
    req_apply(handle, |s| s.method = method.as_str().to_uppercase());
    handle
}

#[axle_native]
fn __axle_stdlib_net_HttpRequest_setBody(handle: i64, body: AxleString) -> i64 {
    req_apply(handle, |s| s.body = body.as_str().to_string());
    handle
}

#[axle_native]
fn __axle_stdlib_net_HttpRequest_addHeader(
    handle: i64,
    name: AxleString,
    value: AxleString,
) -> i64 {
    req_apply(handle, |s| {
        s.headers
            .push((name.as_str().to_string(), value.as_str().to_string()))
    });
    handle
}

#[axle_native]
fn __axle_stdlib_net_HttpRequest_setTimeoutMillis(handle: i64, millis: i32) -> i64 {
    req_apply(handle, |s| {
        s.timeout_millis = Some(millis.max(0) as u64);
    });
    handle
}

#[axle_native]
fn __axle_stdlib_net_HttpRequest_getUrl(handle: i64) -> AxleString {
    let out = handles::with::<HttpRequestHandle, String>(handle, |r| r.0.lock().url.clone())
        .unwrap_or_default();
    AxleString::from_rust(out)
}

#[axle_native]
fn __axle_stdlib_net_HttpRequest_getMethod(handle: i64) -> AxleString {
    let out = handles::with::<HttpRequestHandle, String>(handle, |r| r.0.lock().method.clone())
        .unwrap_or_default();
    AxleString::from_rust(out)
}

#[axle_native]
fn __axle_stdlib_net_HttpRequest_getBody(handle: i64) -> AxleString {
    let out = handles::with::<HttpRequestHandle, String>(handle, |r| r.0.lock().body.clone())
        .unwrap_or_default();
    AxleString::from_rust(out)
}

// ============================================================================
// FFI — HttpResponse accessors
// ============================================================================

#[axle_native]
fn __axle_stdlib_net_HttpResponse_new() -> i64 {
    0
}

#[axle_native]
fn __axle_stdlib_net_HttpResponse_statusCode(handle: i64) -> i32 {
    handles::with_or_default::<HttpResponseHandle, i32>(handle, 0, |r| r.0.status)
}

#[axle_native]
fn __axle_stdlib_net_HttpResponse_body(handle: i64) -> AxleString {
    let out = handles::with::<HttpResponseHandle, String>(handle, |r| r.0.body.clone())
        .unwrap_or_default();
    AxleString::from_rust(out)
}

#[axle_native]
fn __axle_stdlib_net_HttpResponse_header(handle: i64, name: AxleString) -> AxleString {
    let out = handles::with::<HttpResponseHandle, String>(handle, |r| {
        r.0.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name.as_str()))
            .map(|(_, v)| v.clone())
            .unwrap_or_default()
    })
    .unwrap_or_default();
    AxleString::from_rust(out)
}

#[axle_native]
fn __axle_stdlib_net_HttpResponse_isSuccess(handle: i64) -> bool {
    handles::with::<HttpResponseHandle, bool>(handle, |r| (200..300).contains(&r.0.status))
        .unwrap_or(false)
}

// ============================================================================
// FFI — HttpClient.send (full request/response cycle)
// ============================================================================

#[axle_native]
fn __axle_stdlib_net_HttpClient_send(_self: i64, request_handle: i64) -> i64 {
    // Snapshot the request state, drop the lock before issuing
    // the blocking HTTP call.
    let snapshot = handles::with::<HttpRequestHandle, HttpRequestState>(request_handle, |r| {
        let s = r.0.lock();
        HttpRequestState {
            url: s.url.clone(),
            method: s.method.clone(),
            body: s.body.clone(),
            headers: s.headers.clone(),
            timeout_millis: s.timeout_millis,
        }
    });
    let Some(state) = snapshot else {
        return 0;
    };
    let mut builder = reqwest::blocking::Client::builder();
    if let Some(ms) = state.timeout_millis {
        builder = builder.timeout(std::time::Duration::from_millis(ms));
    }
    let client = match builder.build() {
        Ok(c) => c,
        Err(_) => return 0,
    };
    let mut req = client.request(
        match state.method.as_str() {
            "GET" => reqwest::Method::GET,
            "POST" => reqwest::Method::POST,
            "PUT" => reqwest::Method::PUT,
            "DELETE" => reqwest::Method::DELETE,
            "PATCH" => reqwest::Method::PATCH,
            "HEAD" => reqwest::Method::HEAD,
            "OPTIONS" => reqwest::Method::OPTIONS,
            // Unknown verbs fall back to GET — bad input would
            // otherwise crash inside reqwest's parser.
            _ => reqwest::Method::GET,
        },
        &state.url,
    );
    for (k, v) in &state.headers {
        req = req.header(k.as_str(), v.as_str());
    }
    if !state.body.is_empty() {
        req = req.body(state.body.clone());
    }
    match req.send() {
        Ok(resp) => {
            let status = resp.status().as_u16() as i32;
            let headers: Vec<(String, String)> = resp
                .headers()
                .iter()
                .filter_map(|(k, v)| {
                    v.to_str()
                        .ok()
                        .map(|s| (k.as_str().to_string(), s.to_string()))
                })
                .collect();
            let body = resp.text().unwrap_or_default();
            handles::register(HttpResponseHandle(HttpResponseState {
                status,
                body,
                headers,
            }))
        }
        Err(_) => 0,
    }
}
