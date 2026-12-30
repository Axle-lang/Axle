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
//! `Socket::from_accepted`. On a stack a worker waits for the peer; in a
//! machine the event loop attempts the accept each time the listener is ready.
//! Both wait on [`ServerSocket::accept_target`] and word a failure the same.
//!
//! # Entry / exit invariants
//!
//! Entry: a `ServerSocket` holds no descriptor until `bind()` lands, and
//! `bind()` runs once: a second one, or one after `close()`, is refused rather
//! than replacing the listener under a flag that already says closed. A bound
//! listener is **non-blocking** from `bind()` on, whichever verb accepts on
//! it: no accept ever sleeps inside `accept(2)`, where a `close()` cannot
//! reach it.
//!
//! Exit: `accept()` on an unbound or closed listener is a typed error naming
//! which, never a wait that cannot end. `close()` clears the table; the
//! descriptor and the reactor registration armed on it — which a machine's accept
//! puts there — go at the **last** owner's drop, so a waiting `accept` holding
//! a clone keeps them until it returns, which a blocking one does within one
//! readiness slice of the close ([`sys::accept_until_closed`]).

#![allow(clippy::not_unsafe_ptr_arg_deref)]

use core::fmt;
use core::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use axle_common::lang::exception_name as exception_class_name;

use axle_runtime::coro::{register_io_eager, FutureWord, IoPollable, PollInterest, ResultDrop};
use axle_runtime::marshal::AxleException;
use axle_stdlib_macros::axle_native;

use super::addr::{checked_port, IpAddr, SocketAddr};
use super::blocking;
use super::refusal::{self, network_refusal, Refusal, Subject};
use super::socket::{LockedServerSocket, LockedSocket, Socket};
use super::sys::{self, Sock, SysError};
use crate::native::class_names::SERVER_SOCKET;
use crate::native::errors::{AxleError, AxleResult};
use crate::native::handles::{self, Handed};

/// The loopback interface, which is the only one a `ServerSocket` binds: a
/// listener reachable from the network is a decision a program states rather
/// than inherits from a port number.
const BIND_INTERFACE: IpAddr = IpAddr::V4([127, 0, 0, 1]);

/// TCP server socket.
pub struct ServerSocket {
    /// The listening descriptor as a shared owner: an `accept` parked in the
    /// kernel holds a clone of it, so `close()` can clear this table without
    /// releasing the descriptor under the worker.
    listener: Option<Arc<Sock>>,
    /// Set by `close()` and read by every accept waiting on the listener — a
    /// one a worker is in ([`sys::accept_until_closed`]) and a parked one the
    /// reactor attempts — which is how the close reaches them.
    closed: Arc<AtomicBool>,
    /// The port as the surface wrote it, checked by `bind()` — the
    /// constructor cannot raise, and narrowing it here would be the wrap the
    /// check exists to prevent.
    requested: i32,
    /// The port the listener actually carries; 0 until `bind()` lands.
    port: u16,
}

/// What an accept holds while it waits: its own share of the listener, so a
/// `close()` clearing the table does not release the descriptor under it, and
/// the flag that close sets.
pub(crate) struct AcceptTarget {
    /// The listening descriptor, non-blocking.
    pub(crate) listener: Arc<Sock>,
    /// Set once the server socket is closed.
    pub(crate) closed: Arc<AtomicBool>,
}

/// Why a `ServerSocket` has no listener to accept on — two different mistakes,
/// worded apart so the message names the one the program made.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum NotAccepting {
    /// `bind()` never landed.
    Unbound,
    /// `close()` ran.
    Closed,
    /// `bind()` ran again on a listener that already holds a descriptor.
    AlreadyBound,
}

impl fmt::Display for NotAccepting {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            NotAccepting::Unbound => {
                write!(f, "{} is not listening (call bind() first)", SERVER_SOCKET)
            }
            NotAccepting::Closed => write!(f, "{} is closed", SERVER_SOCKET),
            NotAccepting::AlreadyBound => write!(f, "{} is already bound", SERVER_SOCKET),
        }
    }
}

impl ServerSocket {
    /// The live listener with the close flag — what every accept waits on.
    pub(crate) fn accept_target(&self) -> Result<AcceptTarget, NotAccepting> {
        match self.listener.as_ref() {
            Some(listener) => Ok(AcceptTarget {
                listener: Arc::clone(listener),
                closed: Arc::clone(&self.closed),
            }),
            None if self.closed.load(Ordering::Acquire) => Err(NotAccepting::Closed),
            None => Err(NotAccepting::Unbound),
        }
    }

    /// Create a new server socket; the port is checked when `bind()` runs.
    pub fn new(port: i32) -> AxleResult<Self> {
        Ok(Self {
            listener: None,
            closed: Arc::new(AtomicBool::new(false)),
            requested: port,
            // A valid request is what `getLocalPort()` reads before `bind()`;
            // an invalid one has no `u16` spelling and reads as the ephemeral
            // request until `bind()` reports it.
            port: checked_port(port).unwrap_or(0),
        })
    }

    /// Bind and start listening. Port `0` requests an ephemeral port from the
    /// OS — `self.port` is updated to the real bound port so
    /// `getLocalPort()` reports something connectable.
    ///
    /// The listener is switched non-blocking here, once, for every accept that
    /// follows — see the module header.
    pub fn bind(&mut self) -> AxleResult<()> {
        // The close flag is never reset, so a listener bound after `close()`
        // would answer "closed" to every accept.
        if self.closed.load(Ordering::Acquire) {
            return Err(AxleError::Network(NotAccepting::Closed.to_string()));
        }
        if self.listener.is_some() {
            return Err(AxleError::Network(NotAccepting::AlreadyBound.to_string()));
        }
        let port = checked_port(self.requested).map_err(|outside| {
            AxleError::Network(refusal::message(
                Subject::Bind,
                Refusal::Port { refusal: outside },
            ))
        })?;
        let bind_error = |e: sys::SysError| {
            AxleError::Network(refusal::message(
                Subject::Bind,
                Refusal::Bind { port, cause: &e },
            ))
        };
        let want = SocketAddr::new(BIND_INTERFACE, port);
        let listener = Sock::bind_listen(&want, sys::LISTEN_BACKLOG_MAX).map_err(bind_error)?;
        listener.set_nonblocking(true).map_err(bind_error)?;
        let bound = listener.local_addr().map_err(bind_error)?;
        self.port = bound.port;
        self.listener = Some(Arc::new(listener));
        Ok(())
    }

    /// The accept target, refused as `accept` reports it.
    fn target_or_refusal(&self) -> AxleResult<AcceptTarget> {
        self.accept_target()
            .map_err(|refusal| AxleError::Network(refusal.to_string()))
    }

    /// Accept an incoming connection, blocking until one arrives.
    ///
    /// The wait leaves the carrier — see [`super::blocking`].
    #[cfg(test)]
    pub fn accept(&self) -> AxleResult<Socket> {
        accept_offloaded(self.target_or_refusal()?)
    }

    /// The port this listener is bound to.
    pub fn get_local_port(&self) -> u16 {
        self.port
    }

    /// Close the listener, releasing the port. A waiting accept — on a worker or
    /// parked — finds the flag set and answers an error; it is then the last
    /// owner, and its return drops the descriptor and its registration.
    pub fn close(&mut self) -> AxleResult<()> {
        self.closed.store(true, Ordering::Release);
        if let Some(listener) = self.listener.take() {
            if Arc::strong_count(&listener) > 1 {
                listener.abandon();
            }
        }
        Ok(())
    }
}

/// Accept one connection on `target`, off the carrier.
///
/// The frame owns the shared listener across the park, so a sibling's
/// `close()` cannot release the descriptor under the worker's wait. The
/// connection comes back blocking — the seam's accept states the mode rather
/// than inheriting the listener's.
fn accept_offloaded(target: AcceptTarget) -> AxleResult<Socket> {
    let AcceptTarget { listener, closed } = target;
    let raw = listener.raw();
    let (peer, addr) = blocking::offload(move || sys::accept_until_closed(raw, &closed))?
        .map_err(|e| accept_failure(&e))?;
    Ok(Socket::from_accepted(peer, addr))
}

/// An accept that did not land, in the words both waits use.
fn accept_failure(cause: &SysError) -> AxleError {
    network_refusal(Subject::Accept, Refusal::Failed(cause))
}

/// An accept the event loop attempts each time the listener is readable.
struct ParkedAccept {
    target: AcceptTarget,
}

impl IoPollable for ParkedAccept {
    fn interest(&self) -> PollInterest {
        PollInterest {
            socket: self.target.listener.raw(),
            write: false,
        }
    }

    fn try_complete(&mut self) -> Option<i64> {
        /// The handle that answers a refused accept.
        const NO_PEER: i64 = 0;

        let accepted = match self.target.closed.load(Ordering::Acquire) {
            true => Err(SysError::Closed),
            false => self.target.listener.accept(),
        };
        match accepted {
            Ok((sock, addr)) => {
                let socket = Socket::from_accepted(sock, addr);
                Some(handles::register_locked(socket))
            }
            Err(e) if e.is_would_block() => None,
            Err(e) => {
                refusal::raise_failure(&accept_failure(&e));
                Some(NO_PEER)
            }
        }
    }

    /// The connection closes with the handle nobody took.
    fn unclaimed(&self) -> ResultDrop {
        Handed::<LockedSocket>::UNCLAIMED
    }
}

// ============================================================================
// FFI — ServerSocket
// ============================================================================

#[axle_native]
fn __axle_stdlib_net_ServerSocket_new(port: i32, _err: *mut AxleException) -> i64 {
    match ServerSocket::new(port) {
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
        handles::HandleRaise::io(SERVER_SOCKET),
        (),
        |s| s.lock().bind(),
    );
}

#[axle_native]
fn __axle_stdlib_net_ServerSocket_accept(handle: i64, _err: *mut AxleException) -> i64 {
    handles::with_or_raise::<LockedServerSocket, _, _>(
        handle,
        handles::HandleRaise::io(SERVER_SOCKET),
        0,
        |s| {
            // The lock is let go before the offload — see
            // `blocking::offload`.
            let target = s.lock().target_or_refusal()?;
            accept_offloaded(target).map(handles::register_locked)
        },
    )
}

/// `accept`'s suspend form. A listener refused here has raised already, and the
/// caller polls for it before it awaits anything.
#[axle_native]
fn __axle_stdlib_net_ServerSocket___pollAccept(handle: i64, _err: *mut AxleException) -> i64 {
    handles::with_or_raise::<LockedServerSocket, _, _>(
        handle,
        handles::HandleRaise::io(SERVER_SOCKET),
        0,
        |s| {
            let target = s.lock().target_or_refusal()?;
            Ok::<_, AxleError>(register_io_eager(Box::new(ParkedAccept { target })))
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
    use std::io::Read;
    use std::net::TcpStream;
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    use super::*;

    /// A bound loopback listener.
    fn bound_server() -> ServerSocket {
        let mut server = ServerSocket::new(0).expect("ServerSocket::new should succeed");
        server.bind().expect("bind a loopback listener");
        server
    }

    /// A port the surface could write but the OS cannot address is refused at
    /// `bind()`, rather than wrapped into a different endpoint (or into the
    /// ephemeral request).
    #[test]
    fn test_bind_refuses_a_port_outside_the_16_bit_range() {
        for requested in [-1, 65536] {
            let mut server =
                ServerSocket::new(requested).expect("constructing a listener records the port");
            let Err(err) = server.bind() else {
                panic!("port {requested} must be refused");
            };
            assert!(
                err.to_string()
                    .contains(&format!("port {requested} is outside")),
                "{err}"
            );
        }
    }

    /// A listener binds once: a second `bind()` would drop the first
    /// listener and free its port under the program, and a `bind()` after
    /// `close()` would install a listener every accept refuses as closed.
    #[test]
    fn test_bind_after_close_or_twice_is_refused() {
        let mut twice = bound_server();
        let port = twice.get_local_port();
        let Err(err) = twice.bind() else {
            panic!("a second bind must be refused");
        };
        assert!(err.to_string().contains("already bound"), "{err}");
        assert_eq!(twice.get_local_port(), port, "the listener is kept");

        let mut closed = bound_server();
        closed.close().expect("close is infallible");
        let Err(err) = closed.bind() else {
            panic!("a bind after close must be refused");
        };
        assert!(err.to_string().contains("is closed"), "{err}");
    }

    /// An ephemeral bind reports the port the OS actually gave it — the
    /// number a client is then told to connect to.
    #[test]
    fn test_bind_port_zero_reports_the_ephemeral_port() {
        let server = bound_server();
        assert_ne!(
            server.get_local_port(),
            0,
            "an ephemeral bind must report a real port"
        );
    }

    /// Accepting on a listener that was never bound is an error rather than
    /// a wait that cannot end, and it says that `bind()` is what is missing.
    #[test]
    fn test_accept_before_bind_is_an_unbound_error() {
        let server = ServerSocket::new(0).expect("ServerSocket::new should succeed");
        assert!(matches!(server.accept_target(), Err(NotAccepting::Unbound)));
        assert!(server.accept().is_err());
    }

    /// Accepting on a listener the program closed says it is closed — not
    /// that `bind()` was never called.
    #[test]
    fn test_accept_after_close_is_a_closed_error() {
        let mut server = bound_server();
        server.close().expect("close is infallible");
        assert!(matches!(server.accept_target(), Err(NotAccepting::Closed)));
        let message = server
            .accept()
            .err()
            .map(|e| e.to_string())
            .unwrap_or_default();
        assert!(
            message.contains("is closed") && !message.contains("bind()"),
            "an accept after close() named the wrong mistake: {message:?}"
        );
    }

    /// A `close()` reaches an accept that is already waiting: the accept
    /// answers an error within a poll slice instead of holding its worker and
    /// the port until a client happens to connect.
    #[test]
    fn test_close_ends_an_accept_already_waiting() {
        let mut server = bound_server();
        let target = server.accept_target().expect("a bound listener");
        let waiting = std::thread::spawn(move || {
            let start = Instant::now();
            let answer = accept_offloaded(target);
            (answer.is_err(), start.elapsed())
        });
        std::thread::sleep(Duration::from_millis(100));
        server.close().expect("close is infallible");
        let (refused, waited) = waiting.join().expect("the accepting thread ends");
        assert!(
            refused,
            "an accept on a closed listener must answer an error"
        );
        assert!(
            waited < Duration::from_secs(5),
            "the close took {waited:?} to reach the waiting accept"
        );
    }

    /// Two accepts wait on one listener and one client connects: readiness
    /// wakes both and one takes the connection. The other must still end at
    /// the close — on a blocking listener it sleeps inside `accept(2)`, where
    /// the close never reaches it, keeping the port and taking the next client.
    #[test]
    fn test_close_ends_the_accept_that_lost_the_race_for_a_connection() {
        let mut server = bound_server();
        let port = server.get_local_port();
        let (answers, answered) = mpsc::channel();
        for _ in 0..2 {
            let target = server.accept_target().expect("a bound listener");
            let answers = answers.clone();
            std::thread::spawn(move || {
                let accepted = accept_offloaded(target).is_ok();
                answers
                    .send(accepted)
                    .expect("the test still listens for the answer");
            });
        }
        // Both accepts reach their readiness wait before the client dials.
        std::thread::sleep(Duration::from_millis(200));
        let client = Sock::connect_timeout(
            &SocketAddr::new(BIND_INTERFACE, port),
            Duration::from_secs(5),
        )
        .expect("connect to the loopback listener");
        let winner = answered.recv_timeout(Duration::from_secs(5));
        assert_eq!(winner, Ok(true), "one accept must take the connection");
        // Let the loser of the race reach whatever it does next.
        std::thread::sleep(Duration::from_millis(200));

        server.close().expect("close is infallible");
        let loser = answered.recv_timeout(Duration::from_secs(5));
        assert_eq!(
            loser,
            Ok(false),
            "the accept that lost the race was never reached by the close"
        );
        drop(client);
    }

    /// An accepted connection nobody takes is closed: the peer reads its end.
    #[test]
    fn test_accept_given_up_after_it_ended_closes_the_connection() {
        const PEER_PATIENCE: Duration = Duration::from_secs(5);

        let server = bound_server();
        let target = server.accept_target().expect("a bound listener");
        let port = server.get_local_port();
        let mut peer = TcpStream::connect(("127.0.0.1", port)).expect("connect");
        peer.set_read_timeout(Some(PEER_PATIENCE)).expect("a limit");
        let mut parked = ParkedAccept { target };
        let deadline = Instant::now() + PEER_PATIENCE;
        let handle = loop {
            match parked.try_complete() {
                Some(handle) => break handle,
                None => assert!(Instant::now() < deadline, "the peer never arrived"),
            }
        };

        let ResultDrop::Native(release) = parked.unclaimed() else {
            panic!("an accepted socket is owned by whoever holds its handle");
        };
        release(handle);
        assert_eq!(peer.read(&mut [0]).ok(), Some(0));
    }

    /// An accept parked on a listener a sibling then closed settles with the
    /// close.
    #[test]
    fn test_close_ends_a_parked_accept_with_a_raise() {
        let mut server = bound_server();
        let target = server.accept_target().expect("a bound listener");
        let mut parked = ParkedAccept { target };
        assert_eq!(parked.try_complete(), None, "no peer yet: the accept parks");

        server.close().expect("close is infallible");
        AxleException::reset_last_raised();
        assert_eq!(parked.try_complete(), Some(0), "the closed accept settles");
        assert!(AxleException::last_raised().is_some());
        AxleException::reset_last_raised();
        // SAFETY: the take hands this thread's armed exception to this frame,
        // its one owner, and the free releases it once; both are null-safe.
        unsafe {
            axle_runtime::exception::axle_exception_free(
                axle_runtime::exception::axle_take_exception(),
            )
        };
    }
}
