//! `Socket` (TCP client) and `ServerSocket` (TCP listener).
//!
//! Both wrap stdlib `TcpStream` / `TcpListener` under the runtime's `Mutex`
//! at the handle registry so mutating methods (`connect`, `bind`, `close`,
//! …) can take exclusive access.
//!
//! `Socket.getInputStream()` / `getOutputStream()` hand out the readable /
//! writable stream objects defined in [`super::stream`]; each shares this
//! socket's inner [`SharedStream`] so they all drive one live `TcpStream`.

#![allow(clippy::not_unsafe_ptr_arg_deref)]

use std::io::{Read, Write};
use std::net::{Shutdown, TcpStream};
use std::sync::Arc;
use std::time::Duration;

use axle_common::lang::exception_name as exception_class_name;
use axle_runtime::marshal::{AxleException, AxleString};
use axle_runtime::sync::Mutex;
use axle_stdlib_macros::axle_native;

use super::server_socket::ServerSocket;
use super::stream::{SocketInputStream, SocketOutputStream};
use crate::native::errors::{AxleError, AxleResult};
use crate::native::handles;

pub(crate) const SOCKET_CLASS: &str = "Socket";
pub(crate) const SERVER_SOCKET_CLASS: &str = "ServerSocket";

pub(crate) type LockedSocket = Mutex<Socket>;
pub(crate) type LockedServerSocket = Mutex<ServerSocket>;

/// The inner `TcpStream` mutex shared between a `Socket` and the
/// `SocketInputStream` / `SocketOutputStream` it hands out. `Option` because `close()`
/// takes the stream to drop it; `Arc` so the streams keep it alive
/// independently of the socket handle.
pub(crate) type SharedStream = Arc<Mutex<Option<TcpStream>>>;

// ============================================================================
// Class impls
// ============================================================================

/// TCP client socket
pub struct Socket {
    stream: SharedStream,
    host: String,
    port: u16,
    connected: bool,
    /// `true` once the async path has switched the stream to
    /// non-blocking. `set_nonblocking` is idempotent but each call is a
    /// syscall (`ioctl(FIONBIO)`); the flag makes the async read/write
    /// ops issue it exactly once instead of per operation.
    nonblocking: bool,
}

impl Socket {
    /// Run `f` on the live stream, switching it non-blocking on the
    /// first call only. The async read/write ops' access path — the
    /// flag collapses one `ioctl(FIONBIO)` per operation to one per
    /// socket. `None` when not connected.
    pub(crate) fn ensure_nonblocking_then<R>(
        &mut self,
        f: impl FnOnce(&TcpStream) -> Option<R>,
    ) -> Option<R> {
        let guard = self.stream.lock();
        let stream = guard.as_ref()?;
        if !self.nonblocking {
            stream.set_nonblocking(true).ok()?;
            self.nonblocking = true;
        }
        f(stream)
    }
    /// Target host for the async connect path.
    pub(crate) fn host_for_async(&self) -> String {
        self.host.clone()
    }

    /// Target port for the async connect path.
    pub(crate) fn port_for_async(&self) -> u16 {
        self.port
    }

    /// Run `f` on the live stream (None when not connected) — the
    /// async read/write ops' access path.
    pub(crate) fn with_stream_for_async<R>(
        &self,
        f: impl FnOnce(&TcpStream) -> Option<R>,
    ) -> Option<R> {
        self.stream.lock().as_ref().and_then(f)
    }

    /// Install the stream a finished `connectAsync` produced and
    /// mark the socket connected.
    pub(crate) fn install_async_stream(&mut self, stream: TcpStream) {
        *self.stream.lock() = Some(stream);
        self.connected = true;
    }

    /// Wrap a freshly `accept`ed peer stream (async accept path).
    pub(crate) fn from_accepted(stream: TcpStream, addr: std::net::SocketAddr) -> Self {
        Self {
            stream: Arc::new(Mutex::new(Some(stream))),
            host: addr.ip().to_string(),
            port: addr.port(),
            connected: true,
            nonblocking: false,
        }
    }

    /// Create a new socket (not yet connected)
    pub fn new(host: &str, port: u16) -> Self {
        Self {
            stream: Arc::new(Mutex::new(None)),
            host: host.to_string(),
            port,
            connected: false,
            nonblocking: false,
        }
    }

    /// Clone the inner stream `Arc` so a `SocketInputStream` or `SocketOutputStream`
    /// can share the live `TcpStream` without copying or owning it.
    pub(crate) fn clone_stream_arc(&self) -> SharedStream {
        Arc::clone(&self.stream)
    }

    /// Connect to remote host, under the default net deadline.
    pub fn connect(&mut self) -> AxleResult<()> {
        self.connect_within(crate::native::net::timeout::default_timeout())
    }

    /// Connect under `timeout`, which bounds **both** phases: DNS resolution
    /// and the per-address connect. An unbounded `TcpStream::connect` hangs on
    /// a black-hole IP, and a caller that asked for a deadline meant the whole
    /// wait — a request bounded at 300 ms that spends the default net deadline
    /// resolving a name has not been bounded at all.
    pub fn connect_within(&mut self, timeout: Duration) -> AxleResult<()> {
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

    /// Bound how long a blocking read or write may wait, in
    /// milliseconds; `0` restores the OS default (wait forever).
    ///
    /// Both directions, because a peer that stops reading hangs a write
    /// exactly as a peer that stops writing hangs a read. Applied to the
    /// live stream, so it is set after `connect()`.
    pub fn set_timeout_millis(&mut self, millis: i32) -> AxleResult<()> {
        let dur = (millis > 0).then(|| Duration::from_millis(millis as u64));
        let guard = self.stream.lock();
        let stream = guard
            .as_ref()
            .ok_or_else(|| AxleError::Network("setTimeoutMillis: not connected".to_string()))?;
        stream
            .set_read_timeout(dur)
            .and_then(|()| stream.set_write_timeout(dur))
            .map_err(|e| AxleError::Network(format!("setTimeoutMillis: {}", e)))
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

    /// Close socket. `shutdown(Both)` first, so the peer observes a clean
    /// FIN even when unread data sits in the receive buffer (a bare drop
    /// would send an abortive RST in that case); then drop the single-owner
    /// `TcpStream`, which `close(2)`s the fd.
    pub fn close(&mut self) -> AxleResult<()> {
        if let Some(stream) = self.stream.lock().take() {
            let _ = stream.shutdown(Shutdown::Both);
        }
        self.connected = false;
        Ok(())
    }
}

// ============================================================================
// FFI — Socket
// ============================================================================

#[axle_native]
fn __axle_stdlib_net_Socket_new(host: AxleString, port: i32) -> i64 {
    handles::register_locked(Socket::new(host.as_str(), port as u16))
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

/// `connect()` under a caller's deadline. `0` keeps the default, so the
/// shim answers for both spellings and the Axle side needs no branch.
#[axle_native]
fn __axle_stdlib_net_Socket_connectWithin(handle: i64, millis: i32, _err: *mut AxleException) {
    let timeout = if millis > 0 {
        Duration::from_millis(millis as u64)
    } else {
        crate::native::net::timeout::default_timeout()
    };
    handles::with_or_raise::<LockedSocket, _, _>(
        handle,
        handles::HandleRaise::io(SOCKET_CLASS),
        (),
        |s| s.lock().connect_within(timeout),
    );
}

#[axle_native]
fn __axle_stdlib_net_Socket_getInputStream(handle: i64, _err: *mut AxleException) -> i64 {
    handles::with_or_raise::<LockedSocket, _, _>(
        handle,
        handles::HandleRaise::io(SOCKET_CLASS),
        0,
        |s| {
            let socket = s.lock();
            if !socket.is_connected() {
                return Err(AxleError::Network(
                    "Socket.getInputStream(): socket not connected".to_string(),
                ));
            }
            Ok(handles::register(SocketInputStream::from_shared(
                socket.clone_stream_arc(),
            )))
        },
    )
}

#[axle_native]
fn __axle_stdlib_net_Socket_getOutputStream(handle: i64, _err: *mut AxleException) -> i64 {
    handles::with_or_raise::<LockedSocket, _, _>(
        handle,
        handles::HandleRaise::io(SOCKET_CLASS),
        0,
        |s| {
            let socket = s.lock();
            if !socket.is_connected() {
                return Err(AxleError::Network(
                    "Socket.getOutputStream(): socket not connected".to_string(),
                ));
            }
            Ok(handles::register(SocketOutputStream::from_shared(
                socket.clone_stream_arc(),
            )))
        },
    )
}

#[axle_native]
fn __axle_stdlib_net_Socket_setTimeoutMillis(handle: i64, millis: i32, _err: *mut AxleException) {
    handles::with_or_raise::<LockedSocket, _, _>(
        handle,
        handles::HandleRaise::io(SOCKET_CLASS),
        (),
        |s| s.lock().set_timeout_millis(millis),
    );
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
    if let Some(Err(e)) = res {
        AxleException::raise(exception_class_name::IO_EXCEPTION, &e.to_string());
    }
}

#[axle_native]
fn __axle_stdlib_net_Socket___release(handle: i64) {
    handles::release::<LockedSocket>(handle);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ptr;

    #[test]
    fn test_socket_new_records_host_and_port() {
        let s = Socket::new("localhost", 8080);
        assert_eq!(s.get_inet_address(), "localhost");
        assert_eq!(s.get_port(), 8080);
    }

    #[test]
    fn test_socket_not_connected_on_creation() {
        let s = Socket::new("127.0.0.1", 1234);
        assert!(!s.is_connected());
    }

    #[test]
    fn test_server_socket_creation_records_port() {
        let server = ServerSocket::new(9090).expect("ServerSocket::new should succeed");
        assert_eq!(server.get_local_port(), 9090);
    }

    /// `getInputStream` on a valid but unconnected socket must raise
    /// `IOException` (not connected) and return the 0 sentinel.
    #[test]
    fn test_get_input_stream_on_unconnected_socket_raises_io_exception() {
        let h = crate::native::handles::register_locked(Socket::new("127.0.0.1", 0));
        let result = __axle_stdlib_net_Socket_getInputStream(h, ptr::null_mut());
        assert_eq!(
            result, 0,
            "getInputStream must return the 0 sentinel when the socket is not connected"
        );
        crate::native::handles::release::<LockedSocket>(h);
    }

    /// `getOutputStream` on a valid but unconnected socket must raise
    /// `IOException` (not connected) and return the 0 sentinel.
    #[test]
    fn test_get_output_stream_on_unconnected_socket_raises_io_exception() {
        let h = crate::native::handles::register_locked(Socket::new("127.0.0.1", 0));
        let result = __axle_stdlib_net_Socket_getOutputStream(h, ptr::null_mut());
        assert_eq!(
            result, 0,
            "getOutputStream must return the 0 sentinel when the socket is not connected"
        );
        crate::native::handles::release::<LockedSocket>(h);
    }

    /// A loopback accept produces a connected socket; `getInputStream` and
    /// `getOutputStream` on that socket must return non-zero handles.
    #[test]
    fn test_get_streams_on_connected_socket_returns_nonzero_handles() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind loopback listener");
        let port = listener.local_addr().expect("local_addr").port();

        // Connect before accepting so the OS completes the handshake.
        let client_tcp =
            std::net::TcpStream::connect(("127.0.0.1", port)).expect("connect to loopback");
        let (server_tcp, _addr) = listener.accept().expect("accept");

        // Build a connected Socket from the client side.
        let mut client = Socket::new("127.0.0.1", port);
        *client.stream.lock() = Some(client_tcp);
        client.connected = true;
        let ch = crate::native::handles::register_locked(client);

        let is_h = __axle_stdlib_net_Socket_getInputStream(ch, ptr::null_mut());
        let os_h = __axle_stdlib_net_Socket_getOutputStream(ch, ptr::null_mut());

        assert!(is_h != 0, "getInputStream must return a non-zero handle");
        assert!(os_h != 0, "getOutputStream must return a non-zero handle");

        // Clean up: drop the peer tcp stream, then release handles.
        drop(server_tcp);
        crate::native::handles::release::<SocketInputStream>(is_h);
        crate::native::handles::release::<SocketOutputStream>(os_h);
        crate::native::handles::release::<LockedSocket>(ch);
    }

    /// A deadline set on a connected socket must end a read the peer
    /// never answers. Without it the read blocks for as long as the peer
    /// holds the connection open, which is the whole failure the request
    /// timeout exists to bound.
    #[test]
    fn test_set_timeout_millis_ends_a_read_no_peer_answers() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind loopback listener");
        let port = listener.local_addr().expect("local_addr").port();
        let client_tcp =
            std::net::TcpStream::connect(("127.0.0.1", port)).expect("connect to loopback");
        // Accepted and then held open, deliberately silent.
        let (_server_tcp, _addr) = listener.accept().expect("accept");

        let mut client = Socket::new("127.0.0.1", port);
        *client.stream.lock() = Some(client_tcp);
        client.connected = true;
        client
            .set_timeout_millis(150)
            .expect("a connected socket accepts a deadline");

        let started = std::time::Instant::now();
        let mut buf = [0u8; 8];
        let read = {
            let mut guard = client.stream.lock();
            let stream = guard.as_mut().expect("the socket is connected");
            stream.read(&mut buf)
        };
        assert!(
            read.is_err(),
            "a silent peer must surface as an error, not as bytes: {read:?}"
        );
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "the read returned only because the deadline fired, not because the peer closed"
        );
    }

    /// The deadline is refused on a socket that has no live stream to
    /// carry it — a caller that sets one before `connect()` must hear so
    /// rather than believe a limit is in force.
    #[test]
    fn test_set_timeout_millis_on_an_unconnected_socket_is_an_error() {
        let mut sock = Socket::new("127.0.0.1", 9);
        assert!(sock.set_timeout_millis(100).is_err());
    }
}
