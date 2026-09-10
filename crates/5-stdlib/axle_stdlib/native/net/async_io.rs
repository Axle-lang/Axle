//! Async socket natives — the IO futures the event loop drives.
//!
//! # Pipeline role
//!
//! Every operation is registered with the runtime's task table; the event
//! loop attempts it each round and parks on its readiness, so N in-flight
//! operations share ONE thread. The returned `i64` is the `Future<T>` handle
//! the generated code awaits.
//!
//! Surface (declared in `net.axle`):
//!
//! ```text
//!   Socket.connectAsync()        : Future<void>
//!   Socket.readAsync(max)        : Future<string>
//!   Socket.writeAsync(data)      : Future<void>
//!   ServerSocket.acceptAsync()   : Future<Socket>
//! ```
//!
//! Errors raise through the exception slot at the await — `try { await … }
//! catch` behaves exactly like the sync verbs.
//!
//! This file is where the socket futures live because the runtime takes them
//! as `IoPollable` trait objects: registering one is a Rust-side act, with no
//! spelling above the FFI boundary. Everything it *does* to a socket goes
//! through [`super::sys`], so no operating system is named here.
//!
//! # Entry / exit invariants
//!
//! Entry: a socket handed to an async verb is switched non-blocking and stays
//! that way — the sync verbs on the same socket would then see "would block",
//! and the either/or is the documented contract.
//!
//! Exit: every future settles exactly once. A vanished handle, a hard error
//! and a closed peer are each raised rather than parked, because a future the
//! reactor will never wake again is one the awaiting machine waits on for the
//! life of the program.

#![allow(clippy::not_unsafe_ptr_arg_deref)]

use axle_common::limits::ASYNC_READ_MAX_BYTES;
use axle_runtime::coro::{
    register_io, register_io_eager, register_offload, register_ready, IoPollable, OffloadOutcome,
    PollInterest, RawSocketHandle,
};
use axle_runtime::marshal::{AxleException, AxleString};
use axle_stdlib_macros::axle_native;

use super::addr::SocketAddr;
use super::socket::Socket;
use super::socket::{LockedServerSocket, LockedSocket, SERVER_SOCKET_CLASS};
use super::sys::{self, Lookup, Sock};
use super::{connect, timeout};
use crate::native::handles;

/// Stack-buffer ceiling for the eager `readAsync` fast path — one page,
/// comfortably covering request-line and header reads. Larger reads keep the
/// heap-buffered [`ReadOp`] path.
const READ_STACK_MAX: usize = 4096;

/// `Socket.connectAsync() : Future<void>` — resolves once the TCP
/// handshake completes, installing the connection on the Socket handle.
///
/// An address literal needs no name lookup, so it takes the readiness-driven
/// connect directly. A hostname would need a resolver round trip, which must
/// not run on the single event-loop thread, so its resolution **and** connect
/// run on an offload worker — identical `Future<void>` semantics, the loop is
/// never blocked.
#[axle_native]
fn __axle_stdlib_net_Socket_connectAsync(handle: i64, _err: *mut AxleException) -> i64 {
    let target = handles::with::<LockedSocket, (String, u16)>(handle, |s| {
        let s = s.lock();
        (s.host_for_async(), s.port_for_async())
    });
    let Some((host, port)) = target else {
        AxleException::io_exception("connectAsync: invalid Socket handle");
        return 0;
    };
    // The numeric-only lookup *is* the literal test: it refuses a name
    // outright and so cannot reach the network, which is the property that
    // decides whether this may run on the event-loop thread at all.
    match sys::resolve(&host, port, Lookup::NumericOnly) {
        Ok(addrs) => match addrs.first() {
            Some(addr) => connect::register_connect(handle, *addr),
            None => register_connect_resolving(handle, host, port),
        },
        Err(_) => register_connect_resolving(handle, host, port),
    }
}

/// Resolve `host:port` and connect, both on an offload worker — for the
/// hostname path of [`__axle_stdlib_net_Socket_connectAsync`], where a
/// blocking lookup cannot run on the event-loop thread. Errors travel
/// through the offload outcome and re-raise on the awaiting thread.
fn register_connect_resolving(socket_handle: i64, host: String, port: u16) -> i64 {
    use axle_common::lang::exception_name::IO_EXCEPTION;
    register_offload(move || {
        let addrs: Vec<SocketAddr> = match sys::resolve(&host, port, Lookup::Resolver) {
            Ok(found) => found,
            Err(e) => return OffloadOutcome::err(IO_EXCEPTION, format!("resolve {}: {}", host, e)),
        };
        // Try each resolved address until one connects: a host may resolve to
        // both an IPv6 and an IPv4 address and only one may be reachable.
        let deadline = timeout::default_timeout();
        let mut last = format!("resolve {}: no address", host);
        for addr in addrs {
            match Sock::connect_timeout(&addr, deadline) {
                Ok(sock) => {
                    return if install_connected_stream(socket_handle, sock) {
                        OffloadOutcome::ok(0)
                    } else {
                        OffloadOutcome::err(
                            IO_EXCEPTION,
                            "connectAsync: socket handle vanished".into(),
                        )
                    };
                }
                Err(e) => last = format!("connect {}: {}", host, e),
            }
        }
        OffloadOutcome::err(IO_EXCEPTION, last)
    })
}

/// `ServerSocket.acceptAsync() : Future<Socket>` — resolves to a
/// fresh connected Socket handle when a peer arrives.
#[axle_native]
fn __axle_stdlib_net_ServerSocket_acceptAsync(handle: i64, _err: *mut AxleException) -> i64 {
    let socket = handles::with::<LockedServerSocket, _>(handle, |s| {
        s.lock().with_listener_nonblocking(|l| Some(l.raw()))
    })
    .flatten();
    let Some(socket) = socket else {
        AxleException::io_exception(&format!(
            "acceptAsync: {} is not listening (call bind() first)",
            SERVER_SOCKET_CLASS
        ));
        return 0;
    };
    register_io_eager(Box::new(AcceptOp {
        server_handle: handle,
        socket,
    }))
}

/// `Socket.readAsync(max) : Future<string>` — resolves to the next
/// chunk of inbound bytes (up to `max`; empty string = EOF).
#[axle_native]
fn __axle_stdlib_net_Socket_readAsync(handle: i64, max: i32, _err: *mut AxleException) -> i64 {
    let Some(socket) = async_stream_handle(handle) else {
        AxleException::io_exception("readAsync: socket is not connected");
        return 0;
    };
    let max = max.clamp(1, ASYNC_READ_MAX_BYTES) as usize;
    // Common case (a small `max` like a request line): read eagerly into a
    // stack buffer. A loopback peer usually has the bytes ready, so the read
    // completes inline and the future settles synchronously — the only
    // allocation is the result `AxleString`, never a throw-away read `Vec`.
    if max <= READ_STACK_MAX {
        let mut buf = [0u8; READ_STACK_MAX];
        match read_step(handle, buf.get_mut(..max).unwrap_or(&mut [])) {
            ReadStep::Read(n) => {
                let read = buf.get(..n).unwrap_or(&[]);
                return register_ready(AxleString::from_bytes(read).into_raw_i64());
            }
            ReadStep::Failed => return register_ready(0),
            // The peer is not ready yet: park with a heap buffer.
            ReadStep::Blocked => {
                return register_io(Box::new(ReadOp {
                    socket_handle: handle,
                    socket,
                    buf: vec![0u8; max],
                }));
            }
        }
    }
    register_io_eager(Box::new(ReadOp {
        socket_handle: handle,
        socket,
        buf: vec![0u8; max],
    }))
}

/// Outcome of a single read attempt on a socket handle.
enum ReadStep {
    /// `n` bytes were read (`0` means clean EOF / closed peer).
    Read(usize),
    /// No data yet; retry when the socket is readable.
    Blocked,
    /// A hard error or a vanished handle — the io_exception is already set.
    Failed,
}

/// Resolve one read attempt on `handle` to a [`ReadStep`], raising the
/// io_exception on the terminal cases. Shared by the eager `readAsync`
/// fast path and the parked [`ReadOp::try_complete`].
fn read_step(handle: i64, buf: &mut [u8]) -> ReadStep {
    match with_socket(handle, |sock| sock.recv(buf)) {
        None => {
            AxleException::io_exception("readAsync: socket is not connected");
            ReadStep::Failed
        }
        Some(Ok(n)) => ReadStep::Read(n),
        Some(Err(e)) if e.is_would_block() => ReadStep::Blocked,
        Some(Err(e)) => {
            AxleException::io_exception(&format!("readAsync: {}", e));
            ReadStep::Failed
        }
    }
}

/// `Socket.writeAsync(data) : Future<void>` — resolves once every
/// byte of `data` is flushed to the kernel.
#[axle_native]
fn __axle_stdlib_net_Socket_writeAsync(
    handle: i64,
    data: AxleString,
    _err: *mut AxleException,
) -> i64 {
    let Some(socket) = async_stream_handle(handle) else {
        AxleException::io_exception("writeAsync: socket is not connected");
        return 0;
    };
    // Flush eagerly straight from the borrowed payload — the common case
    // (a loopback / unsaturated peer) accepts every byte in one go, so the
    // future resolves synchronously and NOTHING is allocated. Only a genuine
    // "would block" with bytes left parks, and then only the unsent tail is
    // copied into the retained `WriteOp` (the borrowed `data` is freed by the
    // caller once this shim returns, so the remainder must outlive it).
    let bytes = data.as_bytes();
    let mut written = 0usize;
    loop {
        if written == bytes.len() {
            return register_ready(0);
        }
        match write_step(handle, bytes.get(written..).unwrap_or(&[])) {
            WriteStep::Wrote(0) => {
                AxleException::io_exception("writeAsync: peer closed the connection");
                return register_ready(0);
            }
            WriteStep::Wrote(n) => written += n,
            WriteStep::Failed => return register_ready(0),
            WriteStep::Blocked => break,
        }
    }
    register_io(Box::new(WriteOp {
        socket_handle: handle,
        socket,
        data: bytes.get(written..).unwrap_or(&[]).to_vec(),
        written: 0,
    }))
}

// ============================================================================
// Shared access helpers
// ============================================================================

/// Run `f` on the Socket handle's live socket.
fn with_socket<R>(handle: i64, f: impl FnOnce(&Sock) -> R) -> Option<R> {
    handles::with::<LockedSocket, Option<R>>(handle, |s| {
        s.lock().with_stream_for_async(|sock| Some(f(sock)))
    })
    .flatten()
}

/// The connected socket's raw handle, switched non-blocking — the async ops
/// own the socket from here on.
fn async_stream_handle(handle: i64) -> Option<RawSocketHandle> {
    handles::with::<LockedSocket, _>(handle, |s| {
        s.lock().ensure_nonblocking_then(|sock| Some(sock.raw()))
    })
    .flatten()
}

/// Outcome of a single write attempt on a socket handle.
enum WriteStep {
    /// `n` bytes accepted by the kernel (`0` means the peer closed).
    Wrote(usize),
    /// The send buffer is full; retry when the socket is writable.
    Blocked,
    /// A hard error or a vanished handle — the io_exception is already set.
    Failed,
}

/// Resolve one write attempt on `handle` to a [`WriteStep`], raising the
/// io_exception itself on the terminal cases. The single source of the
/// attempt→step transition — shared by the eager flush in `writeAsync` and
/// the parked [`WriteOp::try_complete`], so the two cannot diverge.
fn write_step(handle: i64, chunk: &[u8]) -> WriteStep {
    match with_socket(handle, |sock| sock.send(chunk)) {
        None => {
            AxleException::io_exception("writeAsync: socket is not connected");
            WriteStep::Failed
        }
        Some(Ok(n)) => WriteStep::Wrote(n),
        Some(Err(e)) if e.is_would_block() => WriteStep::Blocked,
        Some(Err(e)) => {
            AxleException::io_exception(&format!("writeAsync: {}", e));
            WriteStep::Failed
        }
    }
}

/// Install the socket a finished connect produced onto the Socket handle.
/// Returns `false` when the handle has vanished — the caller decides how to
/// surface that: the reactor's connect op (event-loop thread) raises through
/// the exception slot, the offload paths (worker thread) report it through
/// the offload outcome so the raise lands on the awaiting thread instead.
#[must_use]
pub(in crate::native::net) fn install_connected_stream(socket_handle: i64, sock: Sock) -> bool {
    handles::with::<LockedSocket, ()>(socket_handle, |s| {
        s.lock().install_async_stream(sock);
    })
    .is_some()
}

// ============================================================================
// The IoPollable impls
// ============================================================================

/// Pending accept on a non-blocking listener.
struct AcceptOp {
    server_handle: i64,
    socket: RawSocketHandle,
}

impl IoPollable for AcceptOp {
    fn interest(&self) -> PollInterest {
        PollInterest {
            socket: self.socket,
            write: false,
        }
    }

    fn try_complete(&mut self) -> Option<i64> {
        let accepted = handles::with::<LockedServerSocket, _>(self.server_handle, |s| {
            s.lock().try_accept_nonblocking()
        });
        match accepted {
            None => {
                AxleException::io_exception("acceptAsync: server handle vanished");
                Some(0)
            }
            Some(None) => {
                AxleException::io_exception("acceptAsync: server is no longer listening");
                Some(0)
            }
            Some(Some(Ok((sock, addr)))) => {
                let socket = Socket::from_accepted(sock, addr);
                Some(handles::register_locked(socket))
            }
            Some(Some(Err(e))) if e.is_would_block() => None,
            Some(Some(Err(e))) => {
                AxleException::io_exception(&format!("acceptAsync: {}", e));
                Some(0)
            }
        }
    }
}

/// Pending read: resolves to an AxleString of the next chunk.
struct ReadOp {
    socket_handle: i64,
    socket: RawSocketHandle,
    /// Read buffer pre-allocated at `readAsync` time and reused across
    /// retries — no extra allocation per retry round.
    buf: Vec<u8>,
}

impl IoPollable for ReadOp {
    fn interest(&self) -> PollInterest {
        PollInterest {
            socket: self.socket,
            write: false,
        }
    }

    fn try_complete(&mut self) -> Option<i64> {
        match read_step(self.socket_handle, &mut self.buf) {
            ReadStep::Read(n) => {
                let read = self.buf.get(..n).unwrap_or(&[]);
                Some(AxleString::from_bytes(read).into_raw_i64())
            }
            ReadStep::Blocked => None,
            ReadStep::Failed => Some(0),
        }
    }
}

/// Pending write-all: keeps flushing until every byte landed.
struct WriteOp {
    socket_handle: i64,
    socket: RawSocketHandle,
    data: Vec<u8>,
    written: usize,
}

impl IoPollable for WriteOp {
    fn interest(&self) -> PollInterest {
        PollInterest {
            socket: self.socket,
            write: true,
        }
    }

    fn try_complete(&mut self) -> Option<i64> {
        while self.written < self.data.len() {
            let chunk = self.data.get(self.written..).unwrap_or(&[]);
            match write_step(self.socket_handle, chunk) {
                WriteStep::Wrote(0) => {
                    AxleException::io_exception("writeAsync: peer closed the connection");
                    return Some(0);
                }
                WriteStep::Wrote(n) => self.written += n,
                WriteStep::Failed => return Some(0),
                WriteStep::Blocked => return None,
            }
        }
        Some(0)
    }
}
