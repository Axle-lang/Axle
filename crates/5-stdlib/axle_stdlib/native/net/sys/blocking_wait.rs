//! The blocking read and write a pool worker runs on a socket's raw handle.
//!
//! # Pipeline role
//!
//! `SocketInputStream::read_into` and `SocketOutputStream::write_data` hand
//! these to a worker ([`crate::native::net::blocking`]) when the bytes cannot
//! move in place. The worker carries a [`BlockingWait`], never the
//! [`Sock`](super::Sock): the last owner's `Drop` releases the reactor
//! registrations of the thread it runs on, and a worker armed none.
//!
//! # Entry / exit invariants
//!
//! Entry: the caller's frame holds a share of the `Sock` for the whole call, so
//! the handle names the same open descriptor until the worker returns.
//!
//! Exit: the kernel is entered only once the descriptor reports ready, so no
//! call sits in a `recv` or a `send` a close cannot reach — Winsock's
//! `shutdown` does not wake a call already blocked in the kernel, and the
//! descriptor itself is not closed while a call still holds it. The owner's
//! close mark is read between readiness slices: a read it reaches answers end
//! of stream, a write [`SysError::Closed`] — [`SysError::AlreadyClosed`] when
//! the mark was up before the write began. The owner's deadline is counted
//! here, because a readiness wait does not honour the one set on the socket.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use axle_runtime::coro::RawSocketHandle;

use super::{millis_of, recv_raw, send_raw, sys, SysError, SysResult, POLL_SLICE_MILLIS};

/// Whether a socket's owner has closed it — set by `close()` and by the last
/// owner's drop, read by every call still waiting on the descriptor.
///
/// Shared rather than read off the `Sock`, because a worker holds the handle
/// and not the owner.
#[derive(Clone, Debug, Default)]
pub(crate) struct CloseFlag(Arc<AtomicBool>);

impl CloseFlag {
    /// Mark the socket closed. Set before the descriptor is shut down, so a
    /// waiter woken by the shutdown already reads it.
    pub(crate) fn set(&self) {
        self.0.store(true, Ordering::Release);
    }

    /// Whether the socket was closed.
    pub(crate) fn is_set(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }
}

/// What a worker running a blocking read or write carries in place of the
/// `Sock`: the handle, the owner's close mark, and the bound the owner set on
/// one call.
#[derive(Clone, Debug)]
pub(crate) struct BlockingWait {
    pub(super) raw: RawSocketHandle,
    pub(super) closed: CloseFlag,
    pub(super) limit: Option<Duration>,
}

impl BlockingWait {
    /// Read into `buf`, waiting for something to arrive. `0` is end of stream —
    /// the peer's, or the owner's `close()` reaching the wait.
    ///
    /// A descriptor in either mode is read the same way: readiness first, then
    /// one `recv`. "Would block" after readiness — another reader took the
    /// bytes — waits again.
    pub(crate) fn recv(&self, buf: &mut [u8]) -> SysResult<usize> {
        let deadline = Deadline::start(self.limit);
        loop {
            if self.closed.is_set() {
                return Ok(0);
            }
            let slice = deadline.next_slice()?;
            match sys::wait_readable(self.raw, slice) {
                Ok(true) => {}
                Ok(false) => continue,
                Err(code) => return self.closed_as_end(SysError::Os(code)),
            }
            if self.closed.is_set() {
                return Ok(0);
            }
            match recv_raw(self.raw, buf) {
                Err(e) if e.is_would_block() => continue,
                Err(e) => return self.closed_as_end(e),
                read => return read,
            }
        }
    }

    /// Send every byte of `data`, waiting until the kernel has taken them all.
    ///
    /// The bound runs from the last progress, as the socket's own send deadline
    /// does: a peer draining slowly is not a peer that stopped. A zero-length
    /// send means the connection is gone, and is reported rather than looped on.
    /// A socket closed before the call is [`SysError::AlreadyClosed`]; one closed
    /// while it waits, [`SysError::Closed`].
    pub(crate) fn send_all(&self, data: &[u8]) -> SysResult<()> {
        if self.closed.is_set() {
            return Err(SysError::AlreadyClosed);
        }
        let mut sent = 0usize;
        let mut deadline = Deadline::start(self.limit);
        while sent < data.len() {
            if self.closed.is_set() {
                return Err(SysError::Closed);
            }
            let slice = deadline.next_slice()?;
            match sys::wait_writable(self.raw, slice) {
                Ok(true) => {}
                Ok(false) => continue,
                Err(code) => return Err(self.closed_or(SysError::Os(code))),
            }
            let chunk = data.get(sent..).unwrap_or(&[]);
            match send_raw(self.raw, chunk) {
                Ok(0) => return Err(SysError::Os(sys::CONNECTION_RESET)),
                Ok(wrote) => {
                    sent = sent.saturating_add(wrote);
                    deadline = Deadline::start(self.limit);
                }
                Err(e) if e.is_would_block() => {}
                Err(e) => return Err(self.closed_or(e)),
            }
        }
        Ok(())
    }

    /// A failed read the owner's close explains is the end of stream the close
    /// promised — Winsock answers a shut-down socket with an error, not `0`.
    fn closed_as_end(&self, failure: SysError) -> SysResult<usize> {
        if self.closed.is_set() {
            Ok(0)
        } else {
            Err(failure)
        }
    }

    /// A failed write the owner's close explains is reported as the close.
    fn closed_or(&self, failure: SysError) -> SysError {
        if self.closed.is_set() {
            SysError::Closed
        } else {
            failure
        }
    }
}

/// The owner's bound on one call, counted across the readiness slices.
struct Deadline {
    until: Option<Instant>,
}

impl Deadline {
    /// Start counting `limit` from now; no limit, or one past what the clock
    /// can represent, waits without a bound.
    fn start(limit: Option<Duration>) -> Self {
        Self {
            until: limit.and_then(|limit| Instant::now().checked_add(limit)),
        }
    }

    /// How long the next readiness wait may last: one slice, or what is left of
    /// the bound when that is less. [`SysError::TimedOut`] once nothing is.
    fn next_slice(&self) -> SysResult<u32> {
        let Some(until) = self.until else {
            return Ok(POLL_SLICE_MILLIS);
        };
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(SysError::TimedOut);
        }
        Ok(millis_of(left).clamp(1, POLL_SLICE_MILLIS))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native::net::addr::{IpAddr, SocketAddr};
    use crate::native::net::sys::{Shutdown, Sock};

    /// A connected loopback pair, built through the seam itself.
    fn loopback_pair() -> (Sock, Sock) {
        let any = SocketAddr::new(IpAddr::V4([127, 0, 0, 1]), 0);
        let listener = Sock::bind_listen(&any, 4).expect("bind a loopback listener");
        let bound = listener.local_addr().expect("the bound address");
        let client = Sock::connect_timeout(&bound, Duration::from_secs(5)).expect("connect");
        let (peer, _addr) = listener.accept().expect("accept");
        (client, peer)
    }

    /// A blocking read on a descriptor an async verb made non-blocking waits
    /// for the bytes instead of answering "would block" as a failure.
    #[test]
    fn test_blocking_recv_on_a_non_blocking_socket_waits_for_the_bytes() {
        let (client, peer) = loopback_pair();
        peer.set_nonblocking(true).expect("non-blocking");

        let writer = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            client.send_all(b"late").expect("send");
            client
        });
        let mut buf = [0u8; 8];
        let read = peer
            .blocking_wait()
            .recv(&mut buf)
            .expect("the read waits, then reads");
        assert_eq!(&buf[..read], b"late");
        drop(writer.join().expect("the writing thread ends"));
    }

    /// The owner's close reaches a read waiting on a blocking descriptor and
    /// ends it as end of stream — on Windows too, where a `recv` already in
    /// the kernel would sleep through the shutdown.
    #[test]
    fn test_blocking_recv_on_a_blocking_socket_ends_once_the_owner_closes() {
        let (_client, peer) = loopback_pair();
        let wait = peer.blocking_wait();
        let reading = std::thread::spawn(move || {
            let mut buf = [0u8; 8];
            wait.recv(&mut buf)
        });
        std::thread::sleep(Duration::from_millis(200));

        let started = Instant::now();
        peer.mark_closed();
        peer.shutdown(Shutdown::Both).expect("shut the socket down");
        let read = reading.join().expect("the reading thread ends");
        assert!(
            matches!(read, Ok(0)),
            "a close must end the read as end of stream: {read:?}"
        );
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "the close took {:?} to reach the read",
            started.elapsed()
        );
    }

    /// The deadline the owner set ends a read nobody answers: the readiness
    /// wait does not honour the socket's own, so the count here must.
    #[test]
    fn test_blocking_recv_past_the_owner_deadline_is_timed_out() {
        let (_client, peer) = loopback_pair();
        peer.set_timeouts(Some(Duration::from_millis(150)))
            .expect("a connected socket accepts a deadline");
        let started = Instant::now();
        let mut buf = [0u8; 8];
        let read = peer.blocking_wait().recv(&mut buf);
        assert!(
            matches!(read, Err(SysError::TimedOut)),
            "a silent peer must end at the deadline: {read:?}"
        );
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    /// A write on a socket its owner closed before the call is refused as
    /// already closed — not a send into a shut-down descriptor, and not worded
    /// as a close that interrupted a wait the call never made.
    #[test]
    fn test_blocking_send_on_a_closed_socket_is_already_closed() {
        let (_client, peer) = loopback_pair();
        peer.mark_closed();
        let sent = peer.blocking_wait().send_all(b"x");
        assert!(matches!(sent, Err(SysError::AlreadyClosed)), "{sent:?}");
    }
}
