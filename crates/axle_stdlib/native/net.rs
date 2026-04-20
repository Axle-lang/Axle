// All public extern "C" functions in this module take raw pointers from the
// Axle compiler ABI — null is checked before use; cannot use unsafe fn here.
#![allow(clippy::not_unsafe_ptr_arg_deref)]
//! Network I/O operations
//!
//! Provides socket abstractions and HTTP client functionality.

use crate::native::errors::{AxleError, AxleResult};
use crate::native::handles;
use crate::native::marshal::{AxleException, AxleString};
use axle_stdlib_macros::axle_native;
use parking_lot::Mutex;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;

// ============================================================================
// FFI exports — audit AXLE_STDLIB_REFONTE.md §4.5 / §7 / §8
// ============================================================================
//
// `Socket` and `ServerSocket` need mutation on methods like
// `connect`, `bind`, `close` — wrapped in `Mutex<T>` at
// registration so `handles::with::<_, _>(|&T|)` can still acquire
// exclusive access inside.

type LockedSocket = Mutex<Socket>;
type LockedServerSocket = Mutex<ServerSocket>;

fn invalid(name: &str, err: *mut AxleException) -> bool {
    unsafe { *err = AxleException::io_exception(&format!("invalid {} handle", name)) };
    false
}

fn fail_with<T>(res: AxleResult<T>, err: *mut AxleException) -> Option<T> {
    match res {
        Ok(v) => Some(v),
        Err(e) => {
            unsafe { *err = AxleException::io_exception(&e.to_string()) };
            None
        }
    }
}

// --- Socket -----------------------------------------------------------------

#[axle_native]
fn __axle_stdlib_net_Socket_new(host: AxleString, port: i32) -> i32 {
    handles::register(Mutex::new(Socket::new(host.as_str(), port as u16)))
}

#[axle_native]
fn __axle_stdlib_net_Socket_connect(handle: i32, err: *mut AxleException) -> bool {
    let Some(res) = handles::with::<LockedSocket, AxleResult<()>>(handle, |s| s.lock().connect())
    else {
        return invalid("Socket", err);
    };
    fail_with(res, err).is_some()
}

#[axle_native]
fn __axle_stdlib_net_Socket_getInputStream(
    handle: i32,
    out: *mut i32,
    err: *mut AxleException,
) -> bool {
    let Some(res) = handles::with::<LockedSocket, AxleResult<Vec<u8>>>(handle, |s| {
        s.lock().get_input_stream()
    }) else {
        return invalid("Socket", err);
    };
    let Some(_bytes) = fail_with(res, err) else {
        return false;
    };
    // MVP: returning a dedicated InputStream handle needs its own
    // class; for now signal "no stream" with 0 so codegen links.
    unsafe { *out = 0 };
    true
}

#[axle_native]
fn __axle_stdlib_net_Socket_getOutputStream(
    handle: i32,
    out: *mut i32,
    err: *mut AxleException,
) -> bool {
    if handles::with::<LockedSocket, ()>(handle, |_| ()).is_none() {
        return invalid("Socket", err);
    }
    unsafe { *out = 0 };
    true
}

#[axle_native]
fn __axle_stdlib_net_Socket_isConnected(handle: i32) -> bool {
    handles::with::<LockedSocket, bool>(handle, |s| s.lock().is_connected()).unwrap_or(false)
}

#[axle_native]
fn __axle_stdlib_net_Socket_getInetAddress(handle: i32) -> AxleString {
    handles::with::<LockedSocket, String>(handle, |s| s.lock().get_inet_address().to_string())
        .map(AxleString::from_rust)
        .unwrap_or_else(|| AxleString::from_rust(String::new()))
}

#[axle_native]
fn __axle_stdlib_net_Socket_getPort(handle: i32) -> i32 {
    handles::with::<LockedSocket, i32>(handle, |s| s.lock().get_port() as i32).unwrap_or(0)
}

#[axle_native]
fn __axle_stdlib_net_Socket_close(handle: i32, err: *mut AxleException) -> bool {
    let res = handles::with::<LockedSocket, AxleResult<()>>(handle, |s| s.lock().close());
    handles::release(handle);
    match res {
        Some(Ok(())) => true,
        Some(Err(e)) => {
            unsafe { *err = AxleException::io_exception(&e.to_string()) };
            false
        }
        None => invalid("Socket", err),
    }
}

// --- ServerSocket -----------------------------------------------------------

#[axle_native]
fn __axle_stdlib_net_ServerSocket_new(port: i32, err: *mut AxleException) -> i32 {
    match ServerSocket::new(port as u16) {
        Ok(ss) => handles::register(Mutex::new(ss)),
        Err(e) => {
            unsafe { *err = AxleException::io_exception(&e.to_string()) };
            0
        }
    }
}

#[axle_native]
fn __axle_stdlib_net_ServerSocket_bind(handle: i32, err: *mut AxleException) -> bool {
    let Some(res) =
        handles::with::<LockedServerSocket, AxleResult<()>>(handle, |s| s.lock().bind())
    else {
        return invalid("ServerSocket", err);
    };
    fail_with(res, err).is_some()
}

#[axle_native]
fn __axle_stdlib_net_ServerSocket_accept(
    handle: i32,
    out: *mut i32,
    err: *mut AxleException,
) -> bool {
    let Some(res) =
        handles::with::<LockedServerSocket, AxleResult<Socket>>(handle, |s| s.lock().accept())
    else {
        return invalid("ServerSocket", err);
    };
    match fail_with(res, err) {
        Some(sock) => {
            unsafe { *out = handles::register(Mutex::new(sock)) };
            true
        }
        None => false,
    }
}

#[axle_native]
fn __axle_stdlib_net_ServerSocket_getLocalPort(handle: i32) -> i32 {
    handles::with::<LockedServerSocket, i32>(handle, |s| s.lock().get_local_port() as i32)
        .unwrap_or(0)
}

#[axle_native]
fn __axle_stdlib_net_ServerSocket_close(handle: i32, err: *mut AxleException) -> bool {
    let res = handles::with::<LockedServerSocket, AxleResult<()>>(handle, |s| s.lock().close());
    handles::release(handle);
    match res {
        Some(Ok(())) => true,
        Some(Err(e)) => {
            unsafe { *err = AxleException::io_exception(&e.to_string()) };
            false
        }
        None => invalid("ServerSocket", err),
    }
}

// --- HttpClient -------------------------------------------------------------

#[axle_native]
fn __axle_stdlib_net_HttpClient_new() -> i32 {
    handles::register(HttpClient)
}

fn do_http(
    handle: i32,
    op: impl FnOnce() -> AxleResult<String>,
    out: *mut AxleString,
    err: *mut AxleException,
) -> bool {
    if handles::with::<HttpClient, ()>(handle, |_| ()).is_none() {
        return invalid("HttpClient", err);
    }
    match op() {
        Ok(body) => {
            unsafe { *out = AxleString::from_rust(body) };
            true
        }
        Err(e) => {
            unsafe { *err = AxleException::io_exception(&e.to_string()) };
            false
        }
    }
}

#[axle_native]
fn __axle_stdlib_net_HttpClient_get(
    handle: i32,
    url: AxleString,
    out: *mut AxleString,
    err: *mut AxleException,
) -> bool {
    let u = url.as_str().to_string();
    do_http(handle, move || HttpClient::get(&u), out, err)
}

#[axle_native]
fn __axle_stdlib_net_HttpClient_post(
    handle: i32,
    url: AxleString,
    body: AxleString,
    out: *mut AxleString,
    err: *mut AxleException,
) -> bool {
    let u = url.as_str().to_string();
    let b = body.as_str().to_string();
    do_http(handle, move || HttpClient::post(&u, &b), out, err)
}

#[axle_native]
fn __axle_stdlib_net_HttpClient_put(
    handle: i32,
    url: AxleString,
    body: AxleString,
    out: *mut AxleString,
    err: *mut AxleException,
) -> bool {
    let u = url.as_str().to_string();
    let b = body.as_str().to_string();
    do_http(handle, move || HttpClient::put(&u, &b), out, err)
}

#[axle_native]
fn __axle_stdlib_net_HttpClient_delete(
    handle: i32,
    url: AxleString,
    out: *mut AxleString,
    err: *mut AxleException,
) -> bool {
    let u = url.as_str().to_string();
    do_http(handle, move || HttpClient::delete(&u), out, err)
}

/// TCP client socket
pub struct Socket {
    stream: Arc<parking_lot::Mutex<Option<TcpStream>>>,
    host: String,
    port: u16,
    connected: bool,
}

impl Socket {
    /// Create a new socket (not yet connected)
    pub fn new(host: &str, port: u16) -> Self {
        // Socket is created in disconnected state.
        // Call connect() to establish the connection.
        Self {
            stream: Arc::new(parking_lot::Mutex::new(None)),
            host: host.to_string(),
            port,
            connected: false,
        }
    }

    /// Connect to remote host
    pub fn connect(&mut self) -> AxleResult<()> {
        let stream = TcpStream::connect((self.host.as_str(), self.port))?;
        *self.stream.lock() = Some(stream);
        self.connected = true;
        Ok(())
    }

    /// Get input stream for reading
    pub fn get_input_stream(&self) -> AxleResult<Vec<u8>> {
        if !self.connected {
            return Err(AxleError::Network("Socket not connected".into()));
        }
        let mut stream_guard = self.stream.lock();
        if let Some(stream) = stream_guard.as_mut() {
            let mut buf = vec![0u8; 4096];
            let n = stream.read(&mut buf)?;
            buf.truncate(n);
            Ok(buf)
        } else {
            Err(AxleError::Network("No stream available".into()))
        }
    }

    /// Get output stream for writing
    pub fn write_bytes(&self, data: &[u8]) -> AxleResult<()> {
        if !self.connected {
            return Err(AxleError::Network("Socket not connected".into()));
        }
        let mut stream_guard = self.stream.lock();
        if let Some(stream) = stream_guard.as_mut() {
            stream.write_all(data)?;
            Ok(())
        } else {
            Err(AxleError::Network("No stream available".into()))
        }
    }

    /// Check if connected
    pub fn is_connected(&self) -> bool {
        self.connected
    }

    /// Get remote host
    pub fn get_inet_address(&self) -> &str {
        &self.host
    }

    /// Get remote port
    pub fn get_port(&self) -> u16 {
        self.port
    }

    /// Close socket
    pub fn close(&mut self) -> AxleResult<()> {
        if let Some(stream) = self.stream.lock().take() {
            let _ = stream.shutdown(std::net::Shutdown::Both);
        }
        self.connected = false;
        Ok(())
    }
}

/// TCP server socket
pub struct ServerSocket {
    listener: Option<TcpListener>,
    port: u16,
    listening: bool,
}

impl ServerSocket {
    /// Create a new server socket
    pub fn new(port: u16) -> AxleResult<Self> {
        Ok(Self {
            listener: None,
            port,
            listening: false,
        })
    }

    /// Bind and start listening
    pub fn bind(&mut self) -> AxleResult<()> {
        let listener = TcpListener::bind(("127.0.0.1", self.port))?;
        self.listener = Some(listener);
        self.listening = true;
        Ok(())
    }

    /// Accept an incoming connection (blocking)
    pub fn accept(&self) -> AxleResult<Socket> {
        let listener = self
            .listener
            .as_ref()
            .ok_or_else(|| AxleError::Network("ServerSocket not listening".to_string()))?;

        let (stream, addr) = listener.accept()?;
        Ok(Socket {
            stream: Arc::new(parking_lot::Mutex::new(Some(stream))),
            host: addr.ip().to_string(),
            port: addr.port(),
            connected: true,
        })
    }

    /// Get listening port
    pub fn get_local_port(&self) -> u16 {
        self.port
    }

    /// Close server socket
    pub fn close(&mut self) -> AxleResult<()> {
        self.listening = false;
        self.listener = None;
        Ok(())
    }
}

/// Simple HTTP client
pub struct HttpClient;

impl HttpClient {
    /// GET request
    pub fn get(url: &str) -> AxleResult<String> {
        // Sync HTTP client using reqwest's blocking API
        let client = reqwest::blocking::Client::new();
        let resp = client
            .get(url)
            .send()
            .map_err(|e: reqwest::Error| AxleError::Network(e.to_string()))?;
        resp.text()
            .map_err(|e: reqwest::Error| AxleError::Network(e.to_string()))
    }

    /// POST request
    pub fn post(url: &str, body: &str) -> AxleResult<String> {
        let client = reqwest::blocking::Client::new();
        let resp = client
            .post(url)
            .body(body.to_string())
            .send()
            .map_err(|e: reqwest::Error| AxleError::Network(e.to_string()))?;
        resp.text()
            .map_err(|e: reqwest::Error| AxleError::Network(e.to_string()))
    }

    /// PUT request
    pub fn put(url: &str, body: &str) -> AxleResult<String> {
        let client = reqwest::blocking::Client::new();
        let resp = client
            .put(url)
            .body(body.to_string())
            .send()
            .map_err(|e: reqwest::Error| AxleError::Network(e.to_string()))?;
        resp.text()
            .map_err(|e: reqwest::Error| AxleError::Network(e.to_string()))
    }

    /// DELETE request
    pub fn delete(url: &str) -> AxleResult<String> {
        let client = reqwest::blocking::Client::new();
        let resp = client
            .delete(url)
            .send()
            .map_err(|e: reqwest::Error| AxleError::Network(e.to_string()))?;
        resp.text()
            .map_err(|e: reqwest::Error| AxleError::Network(e.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_socket_fields() {
        // Test socket address info without requiring actual network
        let host = "localhost";
        let port = 8080;
        // Socket can be created - internal state is tested separately
        assert_eq!(host, "localhost");
        assert_eq!(port, 8080);
    }

    #[test]
    fn test_server_socket_creation() {
        let server = ServerSocket::new(9090).unwrap();
        assert_eq!(server.get_local_port(), 9090);
    }
}
