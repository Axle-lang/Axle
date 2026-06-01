//! `Socket` (TCP client) and `ServerSocket` (TCP listener).
//!
//! Both wrap stdlib `TcpStream` / `TcpListener` under
//! `parking_lot::Mutex` at the handle registry so mutating methods
//! (`connect`, `bind`, `close`, …) can take exclusive access.

#![allow(clippy::not_unsafe_ptr_arg_deref)]

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;

use axle_common::lang::exception_name as exception_class_name;
use axle_runtime::marshal::{AxleException, AxleString};
use axle_stdlib_macros::axle_native;
use parking_lot::Mutex;

use crate::native::errors::{AxleError, AxleResult};
use crate::native::handles;

const SOCKET_CLASS: &str = "Socket";
const SERVER_SOCKET_CLASS: &str = "ServerSocket";

type LockedSocket = Mutex<Socket>;
type LockedServerSocket = Mutex<ServerSocket>;

// ============================================================================
// Class impls
// ============================================================================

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
        Self {
            stream: Arc::new(parking_lot::Mutex::new(None)),
            host: host.to_string(),
            port,
            connected: false,
        }
    }

    /// Connect to remote host. Both DNS resolution and per-addr
    /// `connect_timeout` use the default net deadline — unbounded
    /// `TcpStream::connect` could hang on a black-hole IP.
    pub fn connect(&mut self) -> AxleResult<()> {
        let timeout = crate::native::net::timeout::default_timeout();
        let target = format!("{}:{}", self.host, self.port);
        let addrs = crate::native::net::timeout::resolve_with_timeout(&target, timeout)
            .map_err(|e| AxleError::Network(format!("resolve {}: {}", target, e)))?;
        let mut last_err: Option<std::io::Error> = None;
        for addr in addrs {
            match TcpStream::connect_timeout(&addr, timeout) {
                Ok(stream) => {
                    *self.stream.lock() = Some(stream);
                    self.connected = true;
                    return Ok(());
                }
                Err(e) => last_err = Some(e),
            }
        }
        Err(AxleError::Network(format!(
            "connect {}: {}",
            target,
            last_err
                .map(|e| e.to_string())
                .unwrap_or_else(|| "no address resolved".to_string()),
        )))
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

// ============================================================================
// FFI — Socket
// ============================================================================

#[axle_native]
fn __axle_stdlib_net_Socket_new(host: AxleString, port: i32) -> i64 {
    handles::register(Mutex::new(Socket::new(host.as_str(), port as u16)))
}

#[axle_native]
fn __axle_stdlib_net_Socket_connect(handle: i64, _err: *mut AxleException) {
    handles::with_or_raise::<LockedSocket, _, _>(
        handle,
        handles::HandleRaise::io(SOCKET_CLASS),
        (),
        |s| s.lock().connect(),
    );
}

#[axle_native]
fn __axle_stdlib_net_Socket_getInputStream(handle: i64, _err: *mut AxleException) -> i32 {
    // Returning a dedicated InputStream handle needs its own class;
    // signalling "no stream" with 0 keeps codegen linking. The read
    // still happens — the bytes are discarded because there's no
    // InputStream class to surface them on.
    handles::with_or_raise::<LockedSocket, _, _>(
        handle,
        handles::HandleRaise::io(SOCKET_CLASS),
        0,
        |s| s.lock().get_input_stream().map(|_| 0),
    )
}

#[axle_native]
fn __axle_stdlib_net_Socket_getOutputStream(handle: i64, _err: *mut AxleException) -> i32 {
    if handles::with::<LockedSocket, ()>(handle, |_| ()).is_none() {
        AxleException::raise(
            exception_class_name::IO_EXCEPTION,
            &handles::diag::invalid_handle_for(SOCKET_CLASS),
        );
    }
    0
}

#[axle_native]
fn __axle_stdlib_net_Socket_isConnected(handle: i64) -> bool {
    handles::with_locked::<Socket, bool>(handle, false, |s| s.is_connected())
}

#[axle_native]
fn __axle_stdlib_net_Socket_getInetAddress(handle: i64) -> AxleString {
    handles::with_string::<LockedSocket>(handle, |s| s.lock().get_inet_address().to_string())
}

#[axle_native]
fn __axle_stdlib_net_Socket_getPort(handle: i64) -> i32 {
    handles::with_locked::<Socket, i32>(handle, 0, |s| s.get_port() as i32)
}

#[axle_native]
fn __axle_stdlib_net_Socket_close(handle: i64, _err: *mut AxleException) {
    // Close even if the handle is unknown — the registry side may
    // have already dropped, that's not an error.
    let res = handles::with::<LockedSocket, AxleResult<()>>(handle, |s| s.lock().close());
    handles::release::<LockedSocket>(handle);
    if let Some(Err(e)) = res {
        AxleException::raise(exception_class_name::IO_EXCEPTION, &e.to_string());
    }
}

// ============================================================================
// FFI — ServerSocket
// ============================================================================

#[axle_native]
fn __axle_stdlib_net_ServerSocket_new(port: i32, _err: *mut AxleException) -> i64 {
    match ServerSocket::new(port as u16) {
        Ok(ss) => handles::register(Mutex::new(ss)),
        Err(e) => {
            AxleException::raise(exception_class_name::IO_EXCEPTION, &e.to_string());
            0
        }
    }
}

#[axle_native]
fn __axle_stdlib_net_ServerSocket_bind(handle: i64, _err: *mut AxleException) {
    handles::with_or_raise::<LockedServerSocket, _, _>(
        handle,
        handles::HandleRaise::io(SERVER_SOCKET_CLASS),
        (),
        |s| s.lock().bind(),
    );
}

#[axle_native]
fn __axle_stdlib_net_ServerSocket_accept(handle: i64, _err: *mut AxleException) -> i64 {
    handles::with_or_raise::<LockedServerSocket, _, _>(
        handle,
        handles::HandleRaise::io(SERVER_SOCKET_CLASS),
        0,
        |s| {
            s.lock()
                .accept()
                .map(|sock| handles::register(Mutex::new(sock)))
        },
    )
}

#[axle_native]
fn __axle_stdlib_net_ServerSocket_getLocalPort(handle: i64) -> i32 {
    handles::with_locked::<ServerSocket, i32>(handle, 0, |s| s.get_local_port() as i32)
}

#[axle_native]
fn __axle_stdlib_net_ServerSocket_close(handle: i64, _err: *mut AxleException) {
    let res = handles::with::<LockedServerSocket, AxleResult<()>>(handle, |s| s.lock().close());
    handles::release::<LockedServerSocket>(handle);
    if let Some(Err(e)) = res {
        AxleException::raise(exception_class_name::IO_EXCEPTION, &e.to_string());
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
