//! `Socket.read` and `Socket.write`, on a stack or without one.
//!
//! The waiting itself is [`super::stream_wait`]'s. What is here is what the two
//! verbs add to it: the connection is the socket's, a read answers text, and a
//! failure opens with the verb.
//!
//! | The verb | On a stack | In a machine |
//! |---|---|---|
//! | `read(max)` | [`TextRead::wait`] | [`TextRead::start`], a `Future<string>` |
//! | `write(data)` | the stream's write | the stream's write future, on a copy |
//!
//! Entry: `max` is any count the program computed; it is clamped here.
//!
//! Exit: an empty string means the peer closed. A socket that is not connected,
//! or that this program closed before or during the wait, is an `IOException`,
//! never an end of stream.

#![allow(clippy::not_unsafe_ptr_arg_deref)]

use std::sync::Arc;

use axle_common::limits::SOCKET_READ_MAX_BYTES;

use axle_runtime::blocker::BlockingCall;
use axle_runtime::coro::{register_io_eager, FutureWord, IoPollable, PollInterest, ResultDrop};
use axle_runtime::marshal::{AxleException, AxleString};
use axle_stdlib_macros::axle_native;

use super::refusal::{self, network_refusal, Refusal, Subject};
use super::socket::{still_holds, LockedSocket, SharedStream, Socket};
use super::stream_wait::{self, Source};
use super::sys::Sock;
use crate::native::caller_buffer::Destination;
use crate::native::errors::{AxleError, AxleResult};
use crate::native::handles;

/// The connection a verb was called on: the descriptor, shared, and the table it
/// was read from, which says whether it is still the socket's.
struct Connection {
    table: SharedStream,
    sock: Arc<Sock>,
}

impl Connection {
    /// The live connection of `socket`, refused under `verb` when it holds none.
    fn of(socket: &Socket, verb: Subject) -> AxleResult<Self> {
        let table = socket.clone_stream_arc();
        let live = table.lock().as_ref().map(Arc::clone);
        let sock = live.ok_or_else(|| not_connected(verb))?;
        Ok(Self { table, sock })
    }

    /// The same, of the socket behind `handle`.
    fn behind(handle: i64, verb: Subject) -> AxleResult<Self> {
        handles::with::<LockedSocket, _>(handle, |s| Self::of(&s.lock(), verb))
            .unwrap_or_else(|| Err(not_connected(verb)))
    }

    /// Whether a `close()` took this connection out of the socket since.
    fn is_closed(&self) -> bool {
        !still_holds(&self.table, &self.sock)
    }
}

fn not_connected(verb: Subject) -> AxleError {
    network_refusal(verb, Refusal::ClosedOrNotConnected)
}

/// One `read(max)`: the connection it was asked on and the room it fills.
struct TextRead {
    connection: Connection,
    room: Vec<u8>,
}

impl TextRead {
    fn new(connection: Connection, max: i32) -> Self {
        let wanted = max.clamp(1, SOCKET_READ_MAX_BYTES) as usize;
        Self {
            connection,
            room: vec![0u8; wanted],
        }
    }

    fn destination(&mut self) -> Destination {
        // SAFETY: the room's heap block stays where it is while `self` moves,
        // `self` outlives the wait it is given to, and nothing reads the room
        // before that wait is over.
        unsafe { Destination::new(self.room.as_mut_ptr(), self.room.len()) }
    }

    /// What the wait answers the program with, once it ended as `read`.
    ///
    /// The close is asked first: a local close leaves a shut-down descriptor
    /// that reads as end of stream, and the caller is owed the close.
    fn text(&self, read: AxleResult<usize>) -> AxleResult<AxleString> {
        if self.connection.is_closed() {
            return Err(network_refusal(Subject::Read, Refusal::SocketClosed));
        }
        let count = read.map_err(|failure| match failure {
            AxleError::Network(cause) => network_refusal(Subject::Read, Refusal::Failed(&cause)),
            other => other,
        })?;
        Ok(AxleString::from_bytes(
            self.room.get(..count).unwrap_or(&[]),
        ))
    }

    /// Read on the caller's stack.
    fn wait(mut self) -> AxleResult<AxleString> {
        let into = self.destination();
        let read = stream_wait::read(&self.connection.sock, into);
        self.text(read)
    }

    /// The `Future<string>` of the read. A socket with a time limit waits on a
    /// worker, which counts it; any other waits on the event loop.
    fn start(mut self) -> AxleResult<i64> {
        let sock = Arc::clone(&self.connection.sock);
        stream_wait::make_nonblocking(&sock)?;
        let into = self.destination();
        if !sock.has_wait_limit() {
            return Ok(register_io_eager(Box::new(ParkedText {
                asked: self,
                into,
            })));
        }
        let BlockingCall { work, finish } = stream_wait::read_on_worker(&sock, into);
        let texted = BlockingCall {
            work,
            finish: move |answered| {
                self.text(finish(answered)).unwrap_or_else(|failure| {
                    refusal::raise_failure(&failure);
                    AxleString::empty()
                })
            },
        };
        Ok(texted.future())
    }
}

/// A read the event loop attempts each time the socket is readable.
struct ParkedText {
    asked: TextRead,
    into: Destination,
}

impl IoPollable for ParkedText {
    fn interest(&self) -> PollInterest {
        PollInterest {
            socket: self.asked.connection.sock.raw(),
            write: false,
        }
    }

    fn try_complete(&mut self) -> Option<i64> {
        /// The word of a `Future<string>` that raised.
        const NO_TEXT: i64 = 0;

        let ended = stream_wait::read_now(&self.asked.connection.sock, &mut self.into)?;
        Some(match self.asked.text(ended) {
            Ok(text) => text.into_raw_i64(),
            Err(failure) => {
                refusal::raise_failure(&failure);
                NO_TEXT
            }
        })
    }

    fn unclaimed(&self) -> ResultDrop {
        AxleString::UNCLAIMED
    }
}

/// The connection `write` sends on, refused once its write side is closed.
fn writable(connection: Connection) -> AxleResult<Arc<Sock>> {
    match connection.sock.is_write_closed() {
        true => Err(network_refusal(Subject::Write, Refusal::AlreadyClosed)),
        false => Ok(connection.sock),
    }
}

/// Send all of `data` on the caller's stack.
fn write_all(connection: Connection, data: &[u8]) -> AxleResult<()> {
    let sock = writable(connection)?;
    // SAFETY: `data` is borrowed for the whole call, which ends with the wait.
    let from = unsafe { Source::new(data.as_ptr(), data.len()) };
    stream_wait::write(&sock, from.under(Subject::Write))
}

/// The `Future<void>` of sending all of `data`. It sends a copy: the caller
/// frees its string once the future is handed back.
fn start_write(connection: Connection, data: &[u8]) -> AxleResult<i64> {
    let sock = writable(connection)?;
    let from = Source::owned(data.to_vec()).under(Subject::Write);
    stream_wait::write_future(sock, from)
}

/// The future a launched function awaits, or `0` beside the raise, which the
/// caller polls for before it awaits anything.
fn future_or_raise(started: AxleResult<i64>) -> i64 {
    started.unwrap_or_else(|failure| {
        refusal::raise_failure(&failure);
        0
    })
}

// ============================================================================
// FFI — Socket.read / Socket.write
// ============================================================================

#[axle_native]
fn __axle_stdlib_net_Socket_read(handle: i64, max: i32, _err: *mut AxleException) -> AxleString {
    Connection::behind(handle, Subject::Read)
        .and_then(|connection| TextRead::new(connection, max).wait())
        .unwrap_or_else(|failure| {
            refusal::raise_failure(&failure);
            AxleString::empty()
        })
}

/// `read`'s suspend form.
#[axle_native]
fn __axle_stdlib_net_Socket___pollRead(handle: i64, max: i32, _err: *mut AxleException) -> i64 {
    future_or_raise(
        Connection::behind(handle, Subject::Read)
            .and_then(|connection| TextRead::new(connection, max).start()),
    )
}

#[axle_native]
fn __axle_stdlib_net_Socket_write(handle: i64, data: AxleString, _err: *mut AxleException) {
    let sent = Connection::behind(handle, Subject::Write)
        .and_then(|connection| write_all(connection, data.as_bytes()));
    if let Err(failure) = sent {
        refusal::raise_failure(&failure);
    }
}

/// `write`'s suspend form.
#[axle_native]
fn __axle_stdlib_net_Socket___pollWrite(
    handle: i64,
    data: AxleString,
    _err: *mut AxleException,
) -> i64 {
    future_or_raise(
        Connection::behind(handle, Subject::Write)
            .and_then(|connection| start_write(connection, data.as_bytes())),
    )
}

#[cfg(test)]
#[path = "socket_wait_tests.rs"]
mod tests;
