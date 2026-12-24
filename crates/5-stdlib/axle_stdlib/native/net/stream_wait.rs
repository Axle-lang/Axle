//! How a byte stream's read or write waits, on a stack or without one.
//!
//! Both begin with the same attempt in place ([`read_now`], [`write_now`]). What
//! the kernel refuses then waits:
//!
//! | The caller | The socket | The wait |
//! |---|---|---|
//! | has a stack | any | a worker waits in slices, on a buffer of its own |
//! | is a machine | no limit set | the event loop repeats the attempt when the socket is ready |
//! | is a machine | `setTimeoutMillis` set a limit | the worker, which counts the limit |
//!
//! Entry: a socket held by its own share, and a buffer the caller keeps until
//! the wait is over. Exit: the count of a read, or a write taken whole; a
//! failure is raised once, where the wait ends.

use core::fmt;
use core::slice;
use std::sync::Arc;

use axle_runtime::blocker::BlockingCall;
use axle_runtime::coro::{register_io_eager, IoPollable, PollInterest};

use super::refusal::{self, network_refusal, Refusal, Subject};
use super::sys::{Sock, SysError};
use crate::native::caller_buffer::Destination;
use crate::native::errors::{AxleError, AxleResult};

/// The bytes a write sends, and how many the kernel has taken.
pub(super) struct Source {
    bytes: Bytes,
    sent: usize,
    /// The verb a failure opens with, `None` for a stream's write.
    verb: Option<Subject>,
}

/// Who holds the bytes of a write while it waits.
enum Bytes {
    /// The caller, for as long as the wait lasts.
    Kept { at: *const u8, len: usize },
    /// The write itself, for a caller that frees its own once the wait began.
    Owned(Vec<u8>),
}

// SAFETY: a wait is filed in the table of the thread that began it, and only
// that thread attempts it or ends it. The bound is the table's, not a move.
unsafe impl Send for Source {}

impl Source {
    /// The `len` bytes at `at`, none of them sent.
    ///
    /// # Safety
    ///
    /// They stay readable and unchanged until the wait this source is given to
    /// is over.
    pub(super) unsafe fn new(at: *const u8, len: usize) -> Self {
        Self {
            bytes: Bytes::Kept { at, len },
            sent: 0,
            verb: None,
        }
    }

    /// A copy the wait keeps, none of it sent.
    pub(super) fn owned(bytes: Vec<u8>) -> Self {
        Self {
            bytes: Bytes::Owned(bytes),
            sent: 0,
            verb: None,
        }
    }

    /// The same write, its failures opening with `verb`.
    pub(super) fn under(self, verb: Subject) -> Self {
        Self {
            verb: Some(verb),
            ..self
        }
    }

    fn unsent(&self) -> &[u8] {
        let all = match &self.bytes {
            // SAFETY: the contract of `new`.
            Bytes::Kept { at, len } => unsafe { slice::from_raw_parts(*at, *len) },
            Bytes::Owned(bytes) => bytes,
        };
        all.get(self.sent..).unwrap_or(&[])
    }
}

/// A failed write, under the verb the program wrote when there is one.
fn write_failure(verb: Option<Subject>, cause: &dyn fmt::Display) -> AxleError {
    match verb {
        Some(verb) => network_refusal(verb, Refusal::Failed(cause)),
        None => AxleError::Network(cause.to_string()),
    }
}

/// Read what has arrived, `None` when nothing has yet. The socket must be
/// non-blocking.
///
/// `0` is end of stream: the peer's, or a `close()` of the read side, which
/// Winsock reports as an error and Linux as an empty read.
pub(super) fn read_now(sock: &Sock, into: &mut Destination) -> Option<AxleResult<usize>> {
    match sock.recv(into.bytes()) {
        Ok(read) => Some(Ok(read)),
        Err(_) if sock.is_read_closed() => Some(Ok(0)),
        Err(e) if e.is_would_block() => None,
        Err(e) => Some(Err(AxleError::Network(e.to_string()))),
    }
}

/// Send what the kernel takes, `None` while some of `from` is left. The socket
/// must be non-blocking.
fn write_now(sock: &Sock, from: &mut Source) -> Option<AxleResult<()>> {
    while !from.unsent().is_empty() {
        let failure = match sock.send(from.unsent()) {
            Ok(0) => SysError::peer_gone(),
            Ok(wrote) => {
                from.sent += wrote;
                continue;
            }
            Err(_) if sock.is_write_closed() => SysError::Closed,
            Err(e) if e.is_would_block() => return None,
            Err(e) => e,
        };
        return Some(Err(write_failure(from.verb, &failure)));
    }
    Some(Ok(()))
}

/// What a worker read, or why it could not.
type Arrived = AxleResult<Vec<u8>>;
/// Whether a worker sent every byte.
type Sent = AxleResult<()>;

/// The read a worker waits for, into a buffer of its own: the caller's cannot
/// cross threads, so `finish` copies back what arrived.
pub(super) fn read_on_worker(
    sock: &Sock,
    mut into: Destination,
) -> BlockingCall<
    impl FnOnce() -> Arrived + Send + 'static,
    impl FnOnce(Option<Arrived>) -> AxleResult<usize>,
> {
    let wait = sock.blocking_wait();
    let wanted = into.len();
    BlockingCall {
        work: move || {
            let mut arrived = vec![0u8; wanted];
            let read = wait
                .recv(&mut arrived)
                .map_err(|e| AxleError::Network(e.to_string()))?;
            arrived.truncate(read);
            Ok(arrived)
        },
        finish: move |answered: Option<Arrived>| {
            let arrived = answered.ok_or(AxleError::AlreadyRaised)??;
            into.receive(&arrived);
            Ok(arrived.len())
        },
    }
}

/// The write a worker waits for, on a copy of what is left to send.
fn write_on_worker(
    sock: &Sock,
    from: &Source,
) -> BlockingCall<impl FnOnce() -> Sent + Send + 'static, impl FnOnce(Option<Sent>) -> Sent> {
    let wait = sock.blocking_wait();
    let left = from.unsent().to_vec();
    let verb = from.verb;
    BlockingCall {
        work: move || wait.send_all(&left).map_err(|e| write_failure(verb, &e)),
        finish: |answered: Option<Sent>| answered.ok_or(AxleError::AlreadyRaised)?,
    }
}

/// Read on the caller's stack. A blocking socket goes to the worker at once: an
/// attempt in place would hold the carrier.
pub(super) fn read(sock: &Sock, mut into: Destination) -> AxleResult<usize> {
    let at_once = match sock.is_nonblocking() {
        true => read_now(sock, &mut into),
        false => None,
    };
    at_once.unwrap_or_else(|| read_on_worker(sock, into).wait())
}

/// Write on the caller's stack.
///
/// The descriptor is switched non-blocking first. A blocking `send` larger than
/// the send buffer sleeps in the kernel until the peer drains it, where neither
/// a close mark nor Winsock's `shutdown` reaches it.
pub(super) fn write(sock: &Sock, mut from: Source) -> AxleResult<()> {
    make_nonblocking(sock)?;
    write_now(sock, &mut from).unwrap_or_else(|| write_on_worker(sock, &from).wait())
}

/// The `Future<i32>` of a read: its count, or `failed` with the failure raised.
pub(super) fn read_future(sock: Arc<Sock>, into: Destination, failed: i32) -> AxleResult<i64> {
    make_nonblocking(&sock)?;
    if !sock.has_wait_limit() {
        return Ok(register_io_eager(Box::new(ParkedRead {
            sock,
            into,
            failed,
        })));
    }
    let BlockingCall { work, finish } = read_on_worker(&sock, into);
    let counted = BlockingCall {
        work,
        finish: move |answered| count_or_raise(finish(answered), failed),
    };
    Ok(counted.future())
}

/// The `Future<void>` of a write, a failure raised where it ends.
pub(super) fn write_future(sock: Arc<Sock>, from: Source) -> AxleResult<i64> {
    make_nonblocking(&sock)?;
    if !sock.has_wait_limit() {
        return Ok(register_io_eager(Box::new(ParkedWrite { sock, from })));
    }
    let BlockingCall { work, finish } = write_on_worker(&sock, &from);
    let raising = BlockingCall {
        work,
        finish: move |answered| {
            finish(answered).unwrap_or_else(|failure| refusal::raise_failure(&failure))
        },
    };
    Ok(raising.future())
}

/// A read the event loop attempts each time the socket is readable.
struct ParkedRead {
    sock: Arc<Sock>,
    into: Destination,
    /// What the read answers beside a raise.
    failed: i32,
}

impl IoPollable for ParkedRead {
    fn interest(&self) -> PollInterest {
        PollInterest {
            socket: self.sock.raw(),
            write: false,
        }
    }

    fn try_complete(&mut self) -> Option<i64> {
        let ended = read_now(&self.sock, &mut self.into)?;
        Some(i64::from(count_or_raise(ended, self.failed)))
    }
}

/// A write the event loop continues each time the socket is writable.
struct ParkedWrite {
    sock: Arc<Sock>,
    from: Source,
}

impl IoPollable for ParkedWrite {
    fn interest(&self) -> PollInterest {
        PollInterest {
            socket: self.sock.raw(),
            write: true,
        }
    }

    fn try_complete(&mut self) -> Option<i64> {
        /// The word a `Future<void>` settles with.
        const VOID: i64 = 0;

        if let Err(failure) = write_now(&self.sock, &mut self.from)? {
            refusal::raise_failure(&failure);
        }
        Some(VOID)
    }
}

pub(super) fn make_nonblocking(sock: &Sock) -> AxleResult<()> {
    if sock.is_nonblocking() {
        return Ok(());
    }
    sock.set_nonblocking(true)
        .map_err(|e| AxleError::Network(e.to_string()))
}

/// The count a read answers its caller with, or `failed` beside the raise.
fn count_or_raise(read: AxleResult<usize>, failed: i32) -> i32 {
    match read {
        // A read is asked for at most an `i32` of bytes.
        Ok(count) => i32::try_from(count).unwrap_or(failed),
        Err(failure) => {
            refusal::raise_failure(&failure);
            failed
        }
    }
}

#[cfg(test)]
#[path = "stream_wait_tests.rs"]
mod tests;
