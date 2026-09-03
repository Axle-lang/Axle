//! `ServerSocket` — the TCP listener half of `std/net`.
//!
//! Split from its client twin because they answer different questions:
//! a listener produces connections, a [`Socket`](super::socket::Socket)
//! consumes one. What they share — the class-name constants and the
//! `Mutex`-wrapped handle aliases — lives with the client, since a
//! listener's whole product is a client socket.
//!
//! `accept()` hands back a connected `Socket` built by
//! `Socket::from_accepted`; the async twin `acceptAsync` lives in
//! [`super::async_io`], which drives the same listener through
//! `with_listener_nonblocking`.

#![allow(clippy::not_unsafe_ptr_arg_deref)]

use std::net::{TcpListener, TcpStream};

use axle_common::lang::exception_name as exception_class_name;
use axle_runtime::marshal::AxleException;
use axle_stdlib_macros::axle_native;

use super::socket::{LockedServerSocket, Socket, SERVER_SOCKET_CLASS};
use crate::native::errors::{AxleError, AxleResult};
use crate::native::handles;

/// TCP server socket
pub struct ServerSocket {
    listener: Option<TcpListener>,
    port: u16,
    listening: bool,
    /// `true` once the async accept path has switched the listener to
    /// non-blocking — same one-`ioctl`-per-socket gate as [`Socket`].
    nonblocking: bool,
}

impl ServerSocket {
    /// Run `f` on the live listener, switching it non-blocking on the
    /// first call only — the async accept path. `None` when not
    /// listening.
    pub(crate) fn with_listener_nonblocking<R>(
        &mut self,
        f: impl FnOnce(&TcpListener) -> Option<R>,
    ) -> Option<R> {
        let listener = self.listener.as_ref()?;
        if !self.nonblocking {
            listener.set_nonblocking(true).ok()?;
            self.nonblocking = true;
        }
        f(listener)
    }

    /// One non-blocking accept attempt. `None` = not listening;
    /// `Some(Err(WouldBlock))` = no peer yet.
    pub(crate) fn try_accept_nonblocking(
        &self,
    ) -> Option<std::io::Result<(TcpStream, std::net::SocketAddr)>> {
        Some(self.listener.as_ref()?.accept())
    }

    /// Create a new server socket
    pub fn new(port: u16) -> AxleResult<Self> {
        Ok(Self {
            listener: None,
            port,
            listening: false,
            nonblocking: false,
        })
    }

    /// Bind and start listening. Port `0` requests an ephemeral
    /// port from the OS — `self.port` is updated to the real bound
    /// port so `getLocalPort()` reports something connectable.
    pub fn bind(&mut self) -> AxleResult<()> {
        let listener = TcpListener::bind(("127.0.0.1", self.port))?;
        self.port = listener.local_addr()?.port();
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
        Ok(Socket::from_accepted(stream, addr))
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
