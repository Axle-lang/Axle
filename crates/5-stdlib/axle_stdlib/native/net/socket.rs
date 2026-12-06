//! `Socket` — the TCP client half of `std/net`.
//!
//! # Pipeline role
//!
//! Wraps an owned [`Sock`], behind the runtime's `Mutex` at the handle
//! registry and an `Arc` at the socket's own table, so a mutating method
//! (`connect`, `close`, …) takes exclusive access while a blocked read or
//! write can hold the descriptor without the lock.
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
//! connect lands; it is connected exactly while its table holds a `Sock`, so
//! the two cannot disagree. A connect installs into the table, never through
//! the handle: the handle may be released while the connect is parked.
//!
//! Exit: `close()` shuts both directions and clears the table, and ends every
//! call still waiting on the descriptor — a blocking read as end of stream, a
//! blocking write and an IO future with an error. The descriptor and its
//! reactor registration go at the last shared owner's drop. Every error is a
//! typed [`AxleError`] carrying the platform's own wording.

#![allow(clippy::not_unsafe_ptr_arg_deref)]

use core::time::Duration;
use std::sync::Arc;

use axle_common::lang::exception_name as exception_class_name;

use axle_runtime::exception;
use axle_runtime::marshal::{AxleException, AxleString};
use axle_runtime::sync::Mutex;
use axle_stdlib_macros::axle_native;

use super::addr::{checked_port, PortOutOfRange, SocketAddr};
use super::connect::{connect_error, offload_connect};
use super::refusal::{network_refusal, Refusal, Subject};
use super::server_socket::ServerSocket;
use super::stream::{SocketInputStream, SocketOutputStream};
use super::sys::{Shutdown, Sock};
use super::timeout;
use crate::native::class_names::SOCKET;
use crate::native::errors::{AxleError, AxleResult};
use crate::native::handles;

pub(crate) type LockedSocket = Mutex<Socket>;
pub(crate) type LockedServerSocket = Mutex<ServerSocket>;

/// How much the test-only [`Socket::get_input_stream`] reads in one call.
#[cfg(test)]
const READ_CHUNK_BYTES: usize = 4096;

/// The inner socket mutex shared between a `Socket` and the
/// `SocketInputStream` / `SocketOutputStream` it hands out. The outer `Arc`
/// keeps the table alive apart from the socket handle; the inner one is the
/// **shared owner** of the descriptor, so a blocked call can let the lock go
/// and still keep it open. `None` once `close()` took it out.
pub(crate) type SharedStream = Arc<Mutex<Option<Arc<Sock>>>>;

/// Install `sock` as the live connection of the socket that owns `stream`.
pub(crate) fn install_into(stream: &SharedStream, sock: Sock) {
    *stream.lock() = Some(Arc::new(sock));
}

/// Whether `sock` is still the connection `stream` holds — `false` once a
/// `close()` took it out, or a later connect replaced it.
pub(crate) fn still_holds(stream: &SharedStream, sock: &Arc<Sock>) -> bool {
    stream
        .lock()
        .as_ref()
        .is_some_and(|live| Arc::ptr_eq(live, sock))
}

// ============================================================================
// Class impls
// ============================================================================

/// TCP client socket.
pub struct Socket {
    stream: SharedStream,
    host: String,
    /// The port as the surface wrote it. Checked when the connect runs, not
    /// here: the constructor cannot raise, and narrowing it now would be the
    /// wrap the check exists to prevent.
    port: i32,
}

/// What a connect needs once the socket's lock is let go: the target, and the
/// table the connection lands in. Owned, so the park holds no borrow of the
/// handle.
pub(crate) struct ConnectTarget {
    /// The host as the program named it.
    pub(crate) host: String,
    /// The port to reach on it.
    pub(crate) port: u16,
    /// The socket's table, where a landed connection is installed.
    pub(crate) stream: SharedStream,
}

impl ConnectTarget {
    /// Resolve and connect under `timeout`, off the carrier, and install the
    /// connection. `timeout` bounds **both** phases: name resolution and the
    /// per-address connect — an unbounded connect hangs on a black-hole IP,
    /// and a caller that asked for a deadline meant the whole wait.
    pub(crate) fn connect(self, timeout: Duration) -> AxleResult<()> {
        match offload_connect(&self.host, self.port, timeout)? {
            Ok(sock) => {
                install_into(&self.stream, sock);
                Ok(())
            }
            Err(failure) => Err(connect_error(&self.host, self.port, &failure)),
        }
    }
}

impl Socket {
    /// The live connection, switched non-blocking — the async read/write ops'
    /// access path. `None` when not connected, or when the switch is refused.
    pub(crate) fn nonblocking_stream(&self) -> Option<Arc<Sock>> {
        let sock = self.stream.lock().as_ref().map(Arc::clone)?;
        if !sock.is_nonblocking() {
            sock.set_nonblocking(true).ok()?;
        }
        Some(sock)
    }

    /// The target of a connect, owned so the lock can be let go before the
    /// connect parks. A port outside `0..=65535` is refused here, at the
    /// first point that can report it.
    pub(crate) fn connect_target(&self) -> Result<ConnectTarget, PortOutOfRange> {
        Ok(ConnectTarget {
            host: self.host.clone(),
            port: checked_port(self.port)?,
            stream: Arc::clone(&self.stream),
        })
    }

    /// Wrap a freshly accepted peer connection.
    pub(crate) fn from_accepted(sock: Sock, addr: SocketAddr) -> Self {
        Self {
            stream: Arc::new(Mutex::new(Some(Arc::new(sock)))),
            host: addr.ip.to_string(),
            port: i32::from(addr.port),
        }
    }

    /// Create a new socket (not yet connected).
    pub fn new(host: &str, port: i32) -> Self {
        Self {
            stream: Arc::new(Mutex::new(None)),
            host: host.to_string(),
            port,
        }
    }

    /// Clone the inner socket `Arc` so a `SocketInputStream` or
    /// `SocketOutputStream` can share the live connection without owning it.
    pub(crate) fn clone_stream_arc(&self) -> SharedStream {
        Arc::clone(&self.stream)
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
            .ok_or_else(|| network_refusal(Subject::SetTimeout, Refusal::ClosedOrNotConnected))?;
        sock.set_timeouts(wait)
            .map_err(|e| network_refusal(Subject::SetTimeout, Refusal::Failed(&e)))
    }

    /// Read the next chunk of inbound bytes, blocking with the stream's lock
    /// held — a shape never allowed on a carrier, so only tests on plain
    /// threads reach it.
    #[cfg(test)]
    pub fn get_input_stream(&self) -> AxleResult<Vec<u8>> {
        let guard = self.stream.lock();
        let sock = guard
            .as_ref()
            .ok_or_else(|| AxleError::Network("Socket not connected".into()))?;
        let mut buf = vec![0u8; READ_CHUNK_BYTES];
        let read = sock
            .recv(&mut buf)
            .map_err(|e| AxleError::Network(e.to_string()))?;
        buf.truncate(read);
        Ok(buf)
    }

    /// Write every byte of `data` to the peer — the test-only twin of
    /// [`Socket::get_input_stream`], for the same reason.
    #[cfg(test)]
    pub fn write_bytes(&self, data: &[u8]) -> AxleResult<()> {
        let guard = self.stream.lock();
        let sock = guard
            .as_ref()
            .ok_or_else(|| AxleError::Network("Socket not connected".into()))?;
        sock.send_all(data)
            .map_err(|e| AxleError::Network(e.to_string()))
    }

    /// Whether a connection is installed.
    pub fn is_connected(&self) -> bool {
        self.stream.lock().is_some()
    }

    /// The remote peer's address as text: the address the connection actually
    /// reached once there is one, whatever name the connect was given; the host
    /// as the program named it before that.
    ///
    /// Read off the live descriptor rather than recorded at connect time, so
    /// every way a connection lands — blocking, async, by name or by address —
    /// answers the same.
    pub fn get_inet_address(&self) -> String {
        let live = self.stream.lock().as_ref().map(Arc::clone);
        live.and_then(|sock| sock.peer_addr().ok())
            .map(|peer| peer.ip.to_string())
            .unwrap_or_else(|| self.host.clone())
    }

    /// The remote (or recorded) port, as the surface wrote it.
    pub fn get_port(&self) -> i32 {
        self.port
    }

    /// Close the socket. Both directions are shut down first, so the peer
    /// observes a clean end-of-stream even when unread data sits in the
    /// receive buffer — a bare drop would send an abortive reset in that
    /// case.
    ///
    /// Clearing the table drops one owner of the descriptor; a call still
    /// holding another keeps it open until the **last** drop. The close mark
    /// goes up first, so every such call notices, ends, and lets that drop come.
    pub fn close(&mut self) -> AxleResult<()> {
        let taken = self.stream.lock().take();
        if let Some(sock) = taken {
            sock.mark_closed();
            let _ = sock.shutdown(Shutdown::Both);
            if Arc::strong_count(&sock) > 1 {
                sock.abandon();
            }
        }
        Ok(())
    }
}

/// Raise `e` as an `IOException`, unless the failure's own raise is already in
/// flight — the class a `catch` is written against.
fn raise_unless_raised(e: &AxleError) {
    // SAFETY: reads this thread's exception slot.
    if !unsafe { exception::axle_has_exception() } {
        AxleException::raise(exception_class_name::IO_EXCEPTION, &e.to_string());
    }
}

/// Connect the socket behind `handle` under `timeout`.
///
/// The target is taken under the lock, which is let go before the park (see
/// `blocking::offload`); the connection lands in the socket's shared table,
/// never through the handle the owner may release meanwhile.
fn connect_handle(handle: i64, timeout: Duration) {
    let target = handles::with_or_raise::<LockedSocket, _, PortOutOfRange>(
        handle,
        handles::HandleRaise::io(SOCKET),
        None,
        |s| s.lock().connect_target().map(Some),
    );
    if let Some(target) = target {
        if let Err(e) = target.connect(timeout) {
            raise_unless_raised(&e);
        }
    }
}

// ============================================================================
// FFI — Socket
// ============================================================================

#[axle_native]
fn __axle_stdlib_net_Socket_new(host: AxleString, port: i32) -> i64 {
    handles::register_locked(Socket::new(host.as_str(), port))
}

#[axle_native]
fn __axle_stdlib_net_Socket_connect(handle: i64, _err: *mut AxleException) {
    connect_handle(handle, timeout::default_timeout());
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
    connect_handle(handle, timeout);
}

#[axle_native]
fn __axle_stdlib_net_Socket_getInputStream(handle: i64, _err: *mut AxleException) -> i64 {
    handles::with_or_raise::<LockedSocket, _, _>(handle, handles::HandleRaise::io(SOCKET), 0, |s| {
        let socket = s.lock();
        if !socket.is_connected() {
            return Err(network_refusal(
                Subject::GetInputStream,
                Refusal::ClosedOrNotConnected,
            ));
        }
        Ok(handles::register(SocketInputStream::from_shared(
            socket.clone_stream_arc(),
        )))
    })
}

#[axle_native]
fn __axle_stdlib_net_Socket_getOutputStream(handle: i64, _err: *mut AxleException) -> i64 {
    handles::with_or_raise::<LockedSocket, _, _>(handle, handles::HandleRaise::io(SOCKET), 0, |s| {
        let socket = s.lock();
        if !socket.is_connected() {
            return Err(network_refusal(
                Subject::GetOutputStream,
                Refusal::ClosedOrNotConnected,
            ));
        }
        Ok(handles::register(SocketOutputStream::from_shared(
            socket.clone_stream_arc(),
        )))
    })
}

#[axle_native]
fn __axle_stdlib_net_Socket_setTimeoutMillis(handle: i64, millis: i32, _err: *mut AxleException) {
    handles::with_or_raise::<LockedSocket, _, _>(
        handle,
        handles::HandleRaise::io(SOCKET),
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
    handles::with_string::<LockedSocket>(handle, |s| s.lock().get_inet_address())
}

#[axle_native]
fn __axle_stdlib_net_Socket_getPort(handle: i64) -> i32 {
    handles::with_locked::<Socket, i32>(handle, 0, |s| s.get_port())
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

        let client = Socket::new("127.0.0.1", port as i32);
        client
            .connect_target()
            .expect("the listener port is in range")
            .connect(Duration::from_secs(5))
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

    /// A socket connected by name reports the address the connection reached,
    /// not the name it was given: the surface promises the resolved address.
    #[test]
    fn test_get_inet_address_of_a_connected_socket_is_the_resolved_address() {
        let mut server = ServerSocket::new(0).expect("ServerSocket::new should succeed");
        server.bind().expect("bind a loopback listener");
        let client = Socket::new("localhost", server.get_local_port() as i32);
        client
            .connect_target()
            .expect("the listener port is in range")
            .connect(Duration::from_secs(5))
            .expect("localhost reaches the loopback listener");
        assert_eq!(client.get_inet_address(), "127.0.0.1");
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

    /// A connect lands in the socket's table, not through the handle: the
    /// handle may be released while the connect is parked, and the connection
    /// still reaches every holder of the table.
    #[test]
    fn test_a_connect_lands_in_the_table_after_the_handle_is_released() {
        let mut server = ServerSocket::new(0).expect("ServerSocket::new should succeed");
        server.bind().expect("bind a loopback listener");
        let handle =
            handles::register_locked(Socket::new("127.0.0.1", server.get_local_port() as i32));
        let target =
            handles::with::<LockedSocket, Result<ConnectTarget, PortOutOfRange>>(handle, |s| {
                s.lock().connect_target()
            })
            .expect("a live handle yields its target")
            .expect("the listener port is in range");
        let table = Arc::clone(&target.stream);
        handles::release::<LockedSocket>(handle);

        target
            .connect(Duration::from_secs(5))
            .expect("connect to the loopback listener");
        assert!(
            table.lock().is_some(),
            "the connection did not land in the table"
        );
    }

    /// A close leaves the socket unconnected and the table every stream shares
    /// empty.
    #[test]
    fn test_close_clears_the_table() {
        let (mut client, _peer) = loopback_pair();
        let table = client.clone_stream_arc();
        client.close().expect("close is infallible");
        assert!(!client.is_connected());
        assert!(table.lock().is_none());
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
        let sock = Socket::new("no-such-host.invalid", 80);
        let err = sock
            .connect_target()
            .expect("80 is in range")
            .connect(Duration::from_secs(5))
            .expect_err("an unknown host cannot be connected to");
        assert!(err.to_string().contains("no-such-host.invalid"));
    }

    /// A port the surface could write but the OS cannot address is refused
    /// where the connect is built, rather than wrapped into another endpoint.
    #[test]
    fn test_connect_target_refuses_a_port_outside_the_16_bit_range() {
        assert!(matches!(
            Socket::new("127.0.0.1", -1).connect_target(),
            Err(PortOutOfRange { port: -1 })
        ));
        assert!(matches!(
            Socket::new("127.0.0.1", 65536).connect_target(),
            Err(PortOutOfRange { port: 65536 })
        ));
    }
}
