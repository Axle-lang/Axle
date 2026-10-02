//! `Socket` — the TCP client half of `std/net`.
//!
//! # Pipeline role
//!
//! Wraps an owned [`Sock`] under the runtime's `Mutex` at the handle registry
//! so mutating methods (`connect`, `close`, …) can take exclusive access.
//! `Socket.getInputStream()` / `getOutputStream()` hand out the readable and
//! writable stream objects defined in [`super::stream`]; each shares this
//! socket's inner [`SharedStream`], so all three drive one live connection.
//!
//! The operating system is not visible from here: every call goes through
//! [`super::sys`], which is the group's one platform seam.
//!
//! # Entry / exit invariants
//!
//! Entry: a `Socket` is created unconnected and holds no descriptor until a
//! connect lands; `connected` and the presence of a `Sock` move together.
//!
//! Exit: `close()` shuts both directions and drops the socket, so the peer
//! observes a clean end-of-stream rather than the abortive reset a bare drop
//! with unread data would send. Every error is a typed [`AxleError`] carrying
//! the platform's own wording.

#![allow(clippy::not_unsafe_ptr_arg_deref)]

use std::sync::Arc;
use std::time::Duration;

use axle_common::lang::exception_name as exception_class_name;

use axle_runtime::marshal::{AxleException, AxleString};
use axle_runtime::sync::Mutex;
use axle_stdlib_macros::axle_native;

use super::addr::SocketAddr;
use super::server_socket::ServerSocket;
use super::stream::{SocketInputStream, SocketOutputStream};
use super::sys::{Shutdown, Sock, SysError};
use super::timeout;
use crate::native::errors::{AxleError, AxleResult};
use crate::native::handles;

pub(crate) const SOCKET_CLASS: &str = "Socket";
pub(crate) const SERVER_SOCKET_CLASS: &str = "ServerSocket";

pub(crate) type LockedSocket = Mutex<Socket>;
pub(crate) type LockedServerSocket = Mutex<ServerSocket>;

/// How much a blocking `getInputStream()` reads in one call.
#[cfg(test)]
const READ_CHUNK_BYTES: usize = 4096;

/// The inner socket mutex shared between a `Socket` and the
/// `SocketInputStream` / `SocketOutputStream` it hands out. `Option` because
/// `close()` takes the socket to drop it; `Arc` so the streams keep it alive
/// independently of the socket handle.
pub(crate) type SharedStream = Arc<Mutex<Option<Sock>>>;

// ============================================================================
// Class impls
// ============================================================================

/// TCP client socket.
pub struct Socket {
    stream: SharedStream,
    host: String,
    port: u16,
    connected: bool,
    /// `true` once the async path has switched the socket to non-blocking.
    /// Setting the mode is idempotent but each call is a syscall; the flag
    /// makes the async read/write ops issue it once per socket instead of
    /// once per operation.
    nonblocking: bool,
}

impl Socket {
    /// Run `f` on the live socket, switching it non-blocking on the first
    /// call only — the async read/write ops' access path. `None` when not
    /// connected.
    pub(crate) fn ensure_nonblocking_then<R>(
        &mut self,
        f: impl FnOnce(&Sock) -> Option<R>,
    ) -> Option<R> {
        let guard = self.stream.lock();
        let sock = guard.as_ref()?;
        if !self.nonblocking {
            sock.set_nonblocking(true).ok()?;
            self.nonblocking = true;
        }
        f(sock)
    }

    /// Target host for the async connect path.
    pub(crate) fn host_for_async(&self) -> String {
        self.host.clone()
    }

    /// Target port for the async connect path.
    pub(crate) fn port_for_async(&self) -> u16 {
        self.port
    }

    /// Run `f` on the live socket (None when not connected) — the async
    /// read/write ops' access path.
    pub(crate) fn with_stream_for_async<R>(&self, f: impl FnOnce(&Sock) -> Option<R>) -> Option<R> {
        self.stream.lock().as_ref().and_then(f)
    }

    /// Install the socket a finished `connectAsync` produced and mark this
    /// one connected.
    pub(crate) fn install_async_stream(&mut self, sock: Sock) {
        *self.stream.lock() = Some(sock);
        self.connected = true;
    }

    /// Wrap a freshly accepted peer connection.
    pub(crate) fn from_accepted(sock: Sock, addr: SocketAddr) -> Self {
        Self {
            stream: Arc::new(Mutex::new(Some(sock))),
            host: addr.ip.to_string(),
            port: addr.port,
            connected: true,
            nonblocking: false,
        }
    }

    /// Create a new socket (not yet connected).
    pub fn new(host: &str, port: u16) -> Self {
        Self {
            stream: Arc::new(Mutex::new(None)),
            host: host.to_string(),
            port,
            connected: false,
            nonblocking: false,
        }
    }

    /// Clone the inner socket `Arc` so a `SocketInputStream` or
    /// `SocketOutputStream` can share the live connection without owning it.
    pub(crate) fn clone_stream_arc(&self) -> SharedStream {
        Arc::clone(&self.stream)
    }

    /// Connect to the remote host, under the default net deadline.
    pub fn connect(&mut self) -> AxleResult<()> {
        self.connect_within(timeout::default_timeout())
    }

    /// Connect under `timeout`, which bounds **both** phases: name resolution
    /// and the per-address connect. An unbounded connect hangs on a
    /// black-hole IP, and a caller that asked for a deadline meant the whole
    /// wait — a request bounded at a fraction of a second that spends the
    /// default net deadline resolving a name has not been bounded at all.
    pub fn connect_within(&mut self, timeout: Duration) -> AxleResult<()> {
        let addrs = timeout::resolve_with_timeout(&self.host, self.port, timeout)
            .map_err(|e| self.network_error("resolve", &e.to_string()))?;
        let mut last: Option<SysError> = None;
        for addr in addrs {
            match Sock::connect_timeout(&addr, timeout) {
                Ok(sock) => {
                    *self.stream.lock() = Some(sock);
                    self.connected = true;
                    return Ok(());
                }
                Err(e) => last = Some(e),
            }
        }
        let reason = last
            .map(|e| e.to_string())
            .unwrap_or_else(|| "no address resolved".to_string());
        Err(self.network_error("connect", &reason))
    }

    /// A failure naming this socket's target, so a caller reading the message
    /// knows which host it is about.
    fn network_error(&self, verb: &str, reason: &str) -> AxleError {
        AxleError::Network(format!("{} {}:{}: {}", verb, self.host, self.port, reason))
    }

    /// Bound how long a blocking read or write may wait, in milliseconds;
    /// `0` restores the OS default (wait forever).
    ///
    /// Both directions, because a peer that stops reading hangs a write
    /// exactly as a peer that stops writing hangs a read. Applied to the live
    /// socket, so it is set after `connect()`.
    pub fn set_timeout_millis(&mut self, millis: i32) -> AxleResult<()> {
        let wait = (millis > 0).then(|| Duration::from_millis(millis as u64));
        let guard = self.stream.lock();
        let sock = guard
            .as_ref()
            .ok_or_else(|| AxleError::Network("setTimeoutMillis: not connected".to_string()))?;
        sock.set_timeouts(wait)
            .map_err(|e| AxleError::Network(format!("setTimeoutMillis: {}", e)))
    }

    /// Read the next chunk of inbound bytes.
    #[cfg(test)]
    pub fn get_input_stream(&self) -> AxleResult<Vec<u8>> {
        if !self.connected {
            return Err(AxleError::Network("Socket not connected".into()));
        }
        let guard = self.stream.lock();
        let sock = guard
            .as_ref()
            .ok_or_else(|| AxleError::Network("No stream available".into()))?;
        let mut buf = vec![0u8; READ_CHUNK_BYTES];
        let read = sock
            .recv(&mut buf)
            .map_err(|e| AxleError::Network(e.to_string()))?;
        buf.truncate(read);
        Ok(buf)
    }

    /// Write every byte of `data` to the peer.
    #[cfg(test)]
    pub fn write_bytes(&self, data: &[u8]) -> AxleResult<()> {
        if !self.connected {
            return Err(AxleError::Network("Socket not connected".into()));
        }
        let guard = self.stream.lock();
        let sock = guard
            .as_ref()
            .ok_or_else(|| AxleError::Network("No stream available".into()))?;
        sock.send_all(data)
            .map_err(|e| AxleError::Network(e.to_string()))
    }

    /// Whether a connect has landed.
    pub fn is_connected(&self) -> bool {
        self.connected
    }

    /// The remote host, as it was named or as the peer's address reads.
    pub fn get_inet_address(&self) -> &str {
        &self.host
    }

    /// The remote port.
    pub fn get_port(&self) -> u16 {
        self.port
    }

    /// Close the socket. Both directions are shut down first, so the peer
    /// observes a clean end-of-stream even when unread data sits in the
    /// receive buffer — a bare drop would send an abortive reset in that
    /// case. Dropping the single-owner `Sock` then releases the descriptor.
    pub fn close(&mut self) -> AxleResult<()> {
        if let Some(sock) = self.stream.lock().take() {
            let _ = sock.shutdown(Shutdown::Both);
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
        timeout::default_timeout()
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
    use std::ptr;
    use std::time::Instant;

    use super::*;
    use crate::native::net::server_socket::ServerSocket;

    /// A bound listener and a client connected to it — the pair every test
    /// below drives, built through this group's own socket seam rather than
    /// through a second networking stack.
    fn loopback_pair() -> (Socket, Socket) {
        let mut server = ServerSocket::new(0).expect("ServerSocket::new should succeed");
        server.bind().expect("bind a loopback listener");
        let port = server.get_local_port();

        let mut client = Socket::new("127.0.0.1", port);
        client
            .connect_within(Duration::from_secs(5))
            .expect("connect to the loopback listener");
        let peer = server.accept().expect("accept the client");
        (client, peer)
    }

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
        let h = handles::register_locked(Socket::new("127.0.0.1", 0));
        let result = __axle_stdlib_net_Socket_getInputStream(h, ptr::null_mut());
        assert_eq!(
            result, 0,
            "getInputStream must return the 0 sentinel when the socket is not connected"
        );
        handles::release::<LockedSocket>(h);
    }

    /// `getOutputStream` on a valid but unconnected socket must raise
    /// `IOException` (not connected) and return the 0 sentinel.
    #[test]
    fn test_get_output_stream_on_unconnected_socket_raises_io_exception() {
        let h = handles::register_locked(Socket::new("127.0.0.1", 0));
        let result = __axle_stdlib_net_Socket_getOutputStream(h, ptr::null_mut());
        assert_eq!(
            result, 0,
            "getOutputStream must return the 0 sentinel when the socket is not connected"
        );
        handles::release::<LockedSocket>(h);
    }

    /// A loopback accept produces a connected socket; `getInputStream` and
    /// `getOutputStream` on that socket must return non-zero handles.
    #[test]
    fn test_get_streams_on_connected_socket_returns_nonzero_handles() {
        let (client, peer) = loopback_pair();
        let ch = handles::register_locked(client);

        let is_h = __axle_stdlib_net_Socket_getInputStream(ch, ptr::null_mut());
        let os_h = __axle_stdlib_net_Socket_getOutputStream(ch, ptr::null_mut());

        assert!(is_h != 0, "getInputStream must return a non-zero handle");
        assert!(os_h != 0, "getOutputStream must return a non-zero handle");

        drop(peer);
        handles::release::<SocketInputStream>(is_h);
        handles::release::<SocketOutputStream>(os_h);
        handles::release::<LockedSocket>(ch);
    }

    /// The bytes a connected socket writes reach the peer verbatim, and the
    /// peer's own write comes back the same way.
    #[test]
    fn test_connected_socket_carries_bytes_both_ways() {
        let (client, peer) = loopback_pair();
        client.write_bytes(b"ping").expect("write to the peer");
        let arrived = peer
            .get_input_stream()
            .expect("the peer reads what was sent");
        assert_eq!(&arrived, b"ping");

        peer.write_bytes(b"pong").expect("the peer answers");
        let back = client.get_input_stream().expect("read the answer");
        assert_eq!(&back, b"pong");
    }

    /// A deadline set on a connected socket must end a read the peer never
    /// answers. Without it the read blocks for as long as the peer holds the
    /// connection open, which is the whole failure the request timeout exists
    /// to bound.
    #[test]
    fn test_set_timeout_millis_ends_a_read_no_peer_answers() {
        let (mut client, _peer) = loopback_pair();
        client
            .set_timeout_millis(150)
            .expect("a connected socket accepts a deadline");

        let started = Instant::now();
        let read = client.get_input_stream();
        assert!(
            read.is_err(),
            "a silent peer must surface as an error, not as bytes: {read:?}"
        );
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "the read returned only because the deadline fired, not because the peer closed"
        );
    }

    /// The deadline is refused on a socket that has no live connection to
    /// carry it — a caller that sets one before `connect()` must hear so
    /// rather than believe a limit is in force.
    #[test]
    fn test_set_timeout_millis_on_an_unconnected_socket_is_an_error() {
        let mut sock = Socket::new("127.0.0.1", 9);
        assert!(sock.set_timeout_millis(100).is_err());
    }

    /// A connect to a host no resolver knows fails, and says so.
    #[test]
    fn test_connect_to_an_unresolvable_host_is_an_error() {
        let mut sock = Socket::new("no-such-host.invalid", 80);
        let err = sock
            .connect_within(Duration::from_secs(5))
            .expect_err("an unknown host cannot be connected to");
        assert!(err.to_string().contains("no-such-host.invalid"));
    }
}
