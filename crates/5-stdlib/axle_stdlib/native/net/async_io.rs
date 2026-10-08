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
//! that way.
//!
//! Exit: every future settles exactly once. A pending future holds its own
//! share of the descriptor and of the table it was read from — never the
//! handle, which the owner may release while it is parked. A future that finds
//! its socket `close()`d raises an `IOException` rather than waiting on a
//! readiness a closed socket may never report; a hard error and a closed peer
//! are raised too, never parked.

#![allow(clippy::not_unsafe_ptr_arg_deref)]

use std::sync::atomic::Ordering;
use std::sync::Arc;

use axle_common::limits::ASYNC_READ_MAX_BYTES;

use axle_runtime::coro::{
    register_io, register_io_eager, register_offload, register_ready, IoPollable, OffloadOutcome,
    PollInterest,
};
use axle_runtime::marshal::{AxleException, AxleString};
use axle_stdlib_macros::axle_native;

use super::addr::SocketAddr;
use super::refusal::{self, Refusal, Subject};
use super::server_socket::AcceptTarget;
use super::socket::{
    install_into, still_holds, LockedServerSocket, LockedSocket, SharedStream, Socket,
};
use super::sys::{self, Lookup, Sock};
use super::{connect, timeout};
use crate::native::class_names::{SERVER_SOCKET, SOCKET};
use crate::native::handles;

/// Stack-buffer ceiling for the eager `readAsync` fast path — one page,
/// comfortably covering request-line and header reads. Larger reads keep the
/// heap-buffered [`ReadOp`] path.
const READ_STACK_MAX: usize = 4096;

/// Stack buffer for a request line, the smallest [`eager_read`] uses.
const READ_STACK_TINY: usize = 256;
/// Stack buffer for a header block, the middle [`eager_read`] size.
const READ_STACK_SMALL: usize = 1024;

/// `Socket.connectAsync() : Future<void>` — resolves once the TCP
/// handshake completes, installing the connection on the Socket's table.
///
/// An address literal needs no name lookup, so it takes the readiness-driven
/// connect directly. A hostname would need a resolver round trip, which must
/// not run on the single event-loop thread, so its resolution **and** connect
/// run on an offload worker — identical `Future<void>` semantics, the loop is
/// never blocked.
#[axle_native]
fn __axle_stdlib_net_Socket_connectAsync(handle: i64, _err: *mut AxleException) -> i64 {
    let target = handles::with::<LockedSocket, _>(handle, |s| s.lock().connect_target());
    let Some(target) = target else {
        refusal::raise(Subject::ConnectAsync, Refusal::InvalidHandle(SOCKET));
        return 0;
    };
    // The numeric-only lookup is the literal test: it never reaches the
    // network, so it may run on the event-loop thread.
    match sys::resolve(&target.host, target.port, Lookup::NumericOnly) {
        Ok(addrs) => match addrs.first() {
            Some(addr) => connect::register_connect(target.stream, *addr),
            None => register_connect_resolving(target.stream, target.host, target.port),
        },
        Err(_) => register_connect_resolving(target.stream, target.host, target.port),
    }
}

/// Resolve `host:port` and connect, both on an offload worker — for the
/// hostname path of [`__axle_stdlib_net_Socket_connectAsync`], where a
/// blocking lookup cannot run on the event-loop thread. Errors travel
/// through the offload outcome and re-raise on the awaiting thread.
///
/// The resolution is held to the group's deadline like every other lookup
/// ([`timeout::resolve_with_timeout`]): a resolver that never answers ends the
/// future instead of holding the worker for good.
fn register_connect_resolving(stream: SharedStream, host: String, port: u16) -> i64 {
    use axle_common::lang::exception_name::IO_EXCEPTION;
    register_offload(move || {
        let deadline = timeout::default_timeout();
        let addrs: Vec<SocketAddr> = match timeout::resolve_with_timeout(&host, port, deadline) {
            Ok(found) => found,
            Err(e) => {
                let reason = Refusal::Resolve {
                    host: &host,
                    cause: &e,
                };
                return OffloadOutcome::err(
                    IO_EXCEPTION,
                    refusal::message(Subject::ConnectAsync, reason),
                );
            }
        };
        // Try each resolved address until one connects: a host may resolve to
        // both an IPv6 and an IPv4 address and only one may be reachable.
        let no_address = Refusal::NoAddress { host: &host };
        let mut last = refusal::message(Subject::ConnectAsync, no_address);
        for addr in addrs {
            match Sock::connect_timeout(&addr, deadline) {
                Ok(sock) => {
                    install_into(&stream, sock);
                    return OffloadOutcome::ok(0);
                }
                Err(e) => {
                    let reason = Refusal::Connect {
                        host: &host,
                        cause: &e,
                    };
                    last = refusal::message(Subject::ConnectAsync, reason);
                }
            }
        }
        OffloadOutcome::err(IO_EXCEPTION, last)
    })
}

/// `ServerSocket.acceptAsync() : Future<Socket>` — resolves to a
/// fresh connected Socket handle when a peer arrives.
#[axle_native]
fn __axle_stdlib_net_ServerSocket_acceptAsync(handle: i64, _err: *mut AxleException) -> i64 {
    let target = handles::with::<LockedServerSocket, _>(handle, |s| s.lock().accept_target());
    match target {
        Some(Ok(target)) => register_io_eager(Box::new(AcceptOp { target })),
        Some(Err(not_accepting)) => {
            refusal::raise(Subject::AcceptAsync, Refusal::Failed(&not_accepting));
            0
        }
        None => {
            refusal::raise(Subject::AcceptAsync, Refusal::InvalidHandle(SERVER_SOCKET));
            0
        }
    }
}

/// `Socket.readAsync(max) : Future<string>` — resolves to the next
/// chunk of inbound bytes (up to `max`; empty string = EOF).
#[axle_native]
fn __axle_stdlib_net_Socket_readAsync(handle: i64, max: i32, _err: *mut AxleException) -> i64 {
    let Some(on) = async_stream(handle) else {
        refusal::raise(Subject::ReadAsync, Refusal::ClosedOrNotConnected);
        return 0;
    };
    let max = max.clamp(1, ASYNC_READ_MAX_BYTES) as usize;
    // A small read is tried eagerly into a stack buffer: a ready peer settles
    // the future inline with no throw-away read `Vec`.
    if max <= READ_STACK_MAX {
        let step = if max <= READ_STACK_TINY {
            eager_read::<READ_STACK_TINY>(&on, max)
        } else if max <= READ_STACK_SMALL {
            eager_read::<READ_STACK_SMALL>(&on, max)
        } else {
            eager_read::<READ_STACK_MAX>(&on, max)
        };
        return match step {
            EagerRead::Settled(handle) => handle,
            // The peer is not ready yet: park with a heap buffer.
            EagerRead::Blocked => register_io(Box::new(ReadOp {
                on,
                buf: vec![0u8; max],
            })),
        };
    }
    register_io_eager(Box::new(ReadOp {
        on,
        buf: vec![0u8; max],
    }))
}

/// How an eager read ended: settled with a future handle, or not ready yet.
enum EagerRead {
    Settled(i64),
    Blocked,
}

/// One inline read attempt into an `N`-byte stack buffer.
///
/// `N` is the smallest of the three buffer sizes that holds `max`, so the zero
/// fill the array costs is proportional to what the caller asked for rather
/// than to the largest buffer the fast path ever uses.
fn eager_read<const N: usize>(on: &StreamShare, max: usize) -> EagerRead {
    let mut buf = [0u8; N];
    match read_step(on, buf.get_mut(..max).unwrap_or(&mut [])) {
        ReadStep::Read(n) => {
            let read = buf.get(..n).unwrap_or(&[]);
            EagerRead::Settled(register_ready(AxleString::from_bytes(read).into_raw_i64()))
        }
        ReadStep::Failed => EagerRead::Settled(register_ready(0)),
        ReadStep::Blocked => EagerRead::Blocked,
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
    let Some(on) = async_stream(handle) else {
        refusal::raise(Subject::WriteAsync, Refusal::ClosedOrNotConnected);
        return 0;
    };
    // Flushed eagerly from the borrowed payload; only a "would block" parks,
    // copying the unsent tail, since `data` is freed once this shim returns.
    let bytes = data.as_bytes();
    let mut written = 0usize;
    loop {
        if written == bytes.len() {
            return register_ready(0);
        }
        match write_step(&on, bytes.get(written..).unwrap_or(&[])) {
            WriteStep::Wrote(0) => {
                refusal::raise(Subject::WriteAsync, Refusal::PeerClosed);
                return register_ready(0);
            }
            WriteStep::Wrote(n) => written += n,
            WriteStep::Failed => return register_ready(0),
            WriteStep::Blocked => break,
        }
    }
    register_io(Box::new(WriteOp {
        on,
        data: bytes.get(written..).unwrap_or(&[]).to_vec(),
        written: 0,
    }))
}

// ============================================================================
// Shared access helpers
// ============================================================================

/// The connection an async read or write runs on: the descriptor, shared, and
/// the table it was read from, which says whether it is still the socket's.
struct StreamShare {
    stream: SharedStream,
    sock: Arc<Sock>,
}

impl StreamShare {
    /// Whether a `close()` took this connection out of the socket since.
    fn is_closed(&self) -> bool {
        !still_holds(&self.stream, &self.sock)
    }

    /// What the reactor watches for this connection.
    fn interest(&self, write: bool) -> PollInterest {
        PollInterest {
            socket: self.sock.raw(),
            write,
        }
    }
}

/// The Socket handle's live connection, switched non-blocking — the async ops
/// own the socket from here on.
fn async_stream(handle: i64) -> Option<StreamShare> {
    handles::with::<LockedSocket, _>(handle, |s| {
        let socket = s.lock();
        let sock = socket.nonblocking_stream()?;
        Some(StreamShare {
            stream: socket.clone_stream_arc(),
            sock,
        })
    })
    .flatten()
}

/// Outcome of a single read attempt on a socket handle.
enum ReadStep {
    /// `n` bytes were read (`0` means clean EOF / closed peer).
    Read(usize),
    /// No data yet; retry when the socket is readable.
    Blocked,
    /// A hard error or a closed socket — the io_exception is already set.
    Failed,
}

/// Resolve one read attempt on `on` to a [`ReadStep`], raising the
/// io_exception on the terminal cases. Shared by the eager `readAsync`
/// fast path and the parked [`ReadOp::try_complete`].
///
/// A closed socket is asked before the descriptor is: a local close leaves a
/// shut-down descriptor that reads as end of stream, and the awaiter is owed
/// the close, not an empty read.
fn read_step(on: &StreamShare, buf: &mut [u8]) -> ReadStep {
    if on.is_closed() {
        refusal::raise(Subject::ReadAsync, Refusal::SocketClosed);
        return ReadStep::Failed;
    }
    match on.sock.recv(buf) {
        Ok(n) => ReadStep::Read(n),
        Err(e) if e.is_would_block() => ReadStep::Blocked,
        Err(e) => {
            refusal::raise(Subject::ReadAsync, Refusal::Failed(&e));
            ReadStep::Failed
        }
    }
}

/// Outcome of a single write attempt on a socket handle.
enum WriteStep {
    /// `n` bytes accepted by the kernel (`0` means the peer closed).
    Wrote(usize),
    /// The send buffer is full; retry when the socket is writable.
    Blocked,
    /// A hard error or a closed socket — the io_exception is already set.
    Failed,
}

/// Resolve one write attempt on `on` to a [`WriteStep`], raising the
/// io_exception itself on the terminal cases. The single source of the
/// attempt→step transition — shared by the eager flush in `writeAsync` and
/// the parked [`WriteOp::try_complete`], so the two cannot diverge.
fn write_step(on: &StreamShare, chunk: &[u8]) -> WriteStep {
    if on.is_closed() {
        refusal::raise(Subject::WriteAsync, Refusal::SocketClosed);
        return WriteStep::Failed;
    }
    match on.sock.send(chunk) {
        Ok(n) => WriteStep::Wrote(n),
        Err(e) if e.is_would_block() => WriteStep::Blocked,
        Err(e) => {
            refusal::raise(Subject::WriteAsync, Refusal::Failed(&e));
            WriteStep::Failed
        }
    }
}

// ============================================================================
// The IoPollable impls
// ============================================================================

/// Pending accept on a non-blocking listener.
struct AcceptOp {
    target: AcceptTarget,
}

impl IoPollable for AcceptOp {
    fn interest(&self) -> PollInterest {
        PollInterest {
            socket: self.target.listener.raw(),
            write: false,
        }
    }

    fn try_complete(&mut self) -> Option<i64> {
        if self.target.closed.load(Ordering::Acquire) {
            refusal::raise(Subject::AcceptAsync, Refusal::ServerSocketClosed);
            return Some(0);
        }
        match self.target.listener.accept() {
            Ok((sock, addr)) => {
                let socket = Socket::from_accepted(sock, addr);
                Some(handles::register_locked(socket))
            }
            Err(e) if e.is_would_block() => None,
            Err(e) => {
                refusal::raise(Subject::AcceptAsync, Refusal::Failed(&e));
                Some(0)
            }
        }
    }
}

/// Pending read: resolves to an AxleString of the next chunk.
struct ReadOp {
    on: StreamShare,
    /// Read buffer pre-allocated at `readAsync` time and reused across
    /// retries — no extra allocation per retry round.
    buf: Vec<u8>,
}

impl IoPollable for ReadOp {
    fn interest(&self) -> PollInterest {
        self.on.interest(false)
    }

    fn try_complete(&mut self) -> Option<i64> {
        match read_step(&self.on, &mut self.buf) {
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
    on: StreamShare,
    data: Vec<u8>,
    written: usize,
}

impl IoPollable for WriteOp {
    fn interest(&self) -> PollInterest {
        self.on.interest(true)
    }

    fn try_complete(&mut self) -> Option<i64> {
        while self.written < self.data.len() {
            let chunk = self.data.get(self.written..).unwrap_or(&[]);
            match write_step(&self.on, chunk) {
                WriteStep::Wrote(0) => {
                    refusal::raise(Subject::WriteAsync, Refusal::PeerClosed);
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

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use axle_runtime::sync::Mutex;

    use super::*;
    use crate::native::net::addr::IpAddr;
    use crate::native::net::server_socket::ServerSocket;

    /// The loopback address with no port — a peer address for a test socket.
    fn loopback() -> SocketAddr {
        SocketAddr::new(IpAddr::V4([127, 0, 0, 1]), 0)
    }

    /// A connected loopback pair, built through the group's own socket seam.
    fn loopback_pair() -> (Sock, Sock) {
        let listener = Sock::bind_listen(&loopback(), 4).expect("bind a loopback listener");
        let bound = listener.local_addr().expect("the bound address");
        let client = Sock::connect_timeout(&bound, Duration::from_secs(5)).expect("connect");
        let (peer, _addr) = listener.accept().expect("accept");
        (client, peer)
    }

    /// A read parked on a socket a sibling then closed settles with the close
    /// instead of an end of stream — or of waiting for a readiness the closed
    /// socket may never report.
    #[test]
    fn test_a_parked_read_on_a_closed_socket_raises_the_close() {
        let (client, _peer) = loopback_pair();
        client.set_nonblocking(true).expect("non-blocking");
        let mut socket = Socket::from_accepted(client, loopback());
        let stream = socket.clone_stream_arc();
        let sock = stream
            .lock()
            .as_ref()
            .map(Arc::clone)
            .expect("a connected socket holds its descriptor");
        let mut op = ReadOp {
            on: StreamShare { stream, sock },
            buf: vec![0u8; 8],
        };
        assert_eq!(
            op.try_complete(),
            None,
            "nothing arrived yet: the read parks"
        );

        socket.close().expect("close is infallible");
        AxleException::reset_last_raised();
        assert_eq!(op.try_complete(), Some(0), "the closed read settles");
        assert!(
            AxleException::last_raised().is_some(),
            "the closed read settled without a raise — an empty read the awaiter takes for EOF"
        );
        AxleException::reset_last_raised();
        // SAFETY: the take hands this thread's armed exception to this frame,
        // its one owner, and the free releases it once; both are null-safe.
        unsafe {
            axle_runtime::exception::axle_exception_free(
                axle_runtime::exception::axle_take_exception(),
            )
        };
    }

    /// An accept parked on a listener a sibling then closed settles with the
    /// close.
    #[test]
    fn test_a_parked_accept_on_a_closed_server_socket_raises_the_close() {
        let mut server = ServerSocket::new(0).expect("a server socket");
        server.bind().expect("bind a loopback listener");
        let Ok(target) = server.accept_target() else {
            panic!("a bound listener yields its accept target");
        };
        let mut op = AcceptOp { target };
        assert_eq!(op.try_complete(), None, "no peer yet: the accept parks");

        server.close().expect("close is infallible");
        AxleException::reset_last_raised();
        assert_eq!(op.try_complete(), Some(0), "the closed accept settles");
        assert!(AxleException::last_raised().is_some());
        AxleException::reset_last_raised();
        // SAFETY: as in the read test above.
        unsafe {
            axle_runtime::exception::axle_exception_free(
                axle_runtime::exception::axle_take_exception(),
            )
        };
    }

    /// The table an op holds is the socket's own: unconnected, it holds no
    /// descriptor and the op reads as closed.
    #[test]
    fn test_an_empty_table_reads_as_closed() {
        let (client, _peer) = loopback_pair();
        let share = StreamShare {
            stream: Arc::new(Mutex::new(None)),
            sock: Arc::new(client),
        };
        assert!(share.is_closed());
    }
}
