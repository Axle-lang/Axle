//! `ServerSocket` — the TCP listener half of `std/net`.
//!
//! # Pipeline role
//!
//! Split from its client twin because they answer different questions: a
//! listener produces connections, a [`Socket`] consumes one. What they share
//! — the class-name constants and the `Mutex`-wrapped handle aliases — lives
//! with the client, since a listener's whole product is a client socket.
//!
//! `accept()` hands back a connected [`Socket`] built by
//! `Socket::from_accepted`; the async twin `acceptAsync` lives in
//! [`super::async_io`], which drives the same listener through
//! [`ServerSocket::with_listener_nonblocking`].
//!
//! # Entry / exit invariants
//!
//! Entry: a `ServerSocket` holds no descriptor until `bind()` lands, and
//! `listening` moves with the presence of that descriptor.
//!
//! Exit: `accept()` on an unbound listener is a typed error, never a wait
//! that cannot end. `close()` drops the descriptor, which releases the port.

#![allow(clippy::not_unsafe_ptr_arg_deref)]

use axle_common::lang::exception_name as exception_class_name;

use axle_runtime::marshal::AxleException;
use axle_stdlib_macros::axle_native;

use super::addr::{IpAddr, SocketAddr};
use super::socket::{LockedServerSocket, Socket, SERVER_SOCKET_CLASS};
use super::sys::{Sock, SysResult};
use crate::native::errors::{AxleError, AxleResult};
use crate::native::handles;

/// How many completed connections the kernel queues before it starts
/// refusing them. Deep enough that a burst of clients is absorbed while the
/// program is between `accept()` calls, and shallow enough that a server
/// which has stopped accepting stops promising.
const ACCEPT_BACKLOG: i32 = 128;

/// The loopback interface, which is the only one a `ServerSocket` binds: a
/// listener reachable from the network is a decision a program states rather
/// than inherits from a port number.
const BIND_INTERFACE: IpAddr = IpAddr::V4([127, 0, 0, 1]);

/// TCP server socket.
pub struct ServerSocket {
    listener: Option<Sock>,
    port: u16,
    listening: bool,
    /// `true` once the async accept path has switched the listener to
    /// non-blocking — the same one-syscall-per-socket gate as [`Socket`].
    nonblocking: bool,
}

impl ServerSocket {
    /// Run `f` on the live listener, switching it non-blocking on the first
    /// call only — the async accept path. `None` when not listening.
    pub(crate) fn with_listener_nonblocking<R>(
        &mut self,
        f: impl FnOnce(&Sock) -> Option<R>,
    ) -> Option<R> {
        let listener = self.listener.as_ref()?;
        if !self.nonblocking {
            listener.set_nonblocking(true).ok()?;
            self.nonblocking = true;
        }
        f(listener)
    }

    /// One accept attempt on the listener. `None` means not listening; an
    /// inner error whose `is_would_block()` holds means no peer has arrived
    /// yet.
    pub(crate) fn try_accept_nonblocking(&self) -> Option<SysResult<(Sock, SocketAddr)>> {
        Some(self.listener.as_ref()?.accept())
    }

    /// Create a new server socket.
    pub fn new(port: u16) -> AxleResult<Self> {
        Ok(Self {
            listener: None,
            port,
            listening: false,
            nonblocking: false,
        })
    }

    /// Bind and start listening. Port `0` requests an ephemeral port from the
    /// OS — `self.port` is updated to the real bound port so
    /// `getLocalPort()` reports something connectable.
    pub fn bind(&mut self) -> AxleResult<()> {
        let want = SocketAddr::new(BIND_INTERFACE, self.port);
        let listener = Sock::bind_listen(&want, ACCEPT_BACKLOG)
            .map_err(|e| AxleError::Network(format!("bind port {}: {}", self.port, e)))?;
        let bound = listener
            .local_addr()
            .map_err(|e| AxleError::Network(format!("bind port {}: {}", self.port, e)))?;
        self.port = bound.port;
        self.listener = Some(listener);
        self.listening = true;
        Ok(())
    }

    /// Accept an incoming connection, blocking until one arrives.
    pub fn accept(&self) -> AxleResult<Socket> {
        let listener = self
            .listener
            .as_ref()
            .ok_or_else(|| AxleError::Network("ServerSocket not listening".to_string()))?;
        let (peer, addr) = listener
            .accept()
            .map_err(|e| AxleError::Network(format!("accept: {}", e)))?;
        Ok(Socket::from_accepted(peer, addr))
    }

    /// The port this listener is bound to.
    pub fn get_local_port(&self) -> u16 {
        self.port
    }

    /// Close the listener, releasing the port.
    pub fn close(&mut self) -> AxleResult<()> {
        self.listening = false;
        self.listener = None;
        Ok(())
    }
}

// ============================================================================
// FFI — ServerSocket
// ============================================================================

#[axle_native]
fn __axle_stdlib_net_ServerSocket_new(port: i32, _err: *mut AxleException) -> i64 {
    match ServerSocket::new(port as u16) {
        Ok(ss) => handles::register_locked(ss),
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
        |s| s.lock().accept().map(handles::register_locked),
    )
}

#[axle_native]
fn __axle_stdlib_net_ServerSocket_getLocalPort(handle: i64) -> i32 {
    handles::with_locked::<ServerSocket, i32>(handle, 0, |s| s.get_local_port() as i32)
}

#[axle_native]
fn __axle_stdlib_net_ServerSocket_close(handle: i64, _err: *mut AxleException) {
    let res = handles::with::<LockedServerSocket, AxleResult<()>>(handle, |s| s.lock().close());
    if let Some(Err(e)) = res {
        AxleException::raise(exception_class_name::IO_EXCEPTION, &e.to_string());
    }
}

#[axle_native]
fn __axle_stdlib_net_ServerSocket___release(handle: i64) {
    handles::release::<LockedServerSocket>(handle);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An ephemeral bind reports the port the OS actually gave it — the
    /// number a client is then told to connect to.
    #[test]
    fn test_bind_port_zero_reports_the_ephemeral_port() {
        let mut server = ServerSocket::new(0).expect("ServerSocket::new should succeed");
        server.bind().expect("bind a loopback listener");
        assert_ne!(
            server.get_local_port(),
            0,
            "an ephemeral bind must report a real port"
        );
    }

    /// Accepting on a listener that was never bound is an error rather than
    /// a wait that cannot end.
    #[test]
    fn test_accept_before_bind_is_an_error() {
        let server = ServerSocket::new(0).expect("ServerSocket::new should succeed");
        assert!(server.accept().is_err());
    }
}
