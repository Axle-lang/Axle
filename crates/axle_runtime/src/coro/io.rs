//! Readiness-driven IO integration — the reactor side of the async runtime.
//!
//! The event loop drives IO futures by calling [`IoPollable::try_complete`]
//! every round (a cheap non-blocking syscall attempt) and `poll(2)`s
//! [`IoPollable::interest`] while parked. Implementations live in the
//! stdlib's async natives; the runtime only schedules.
//!
//! [`register_io`] and [`register_io_eager`] are the entry points for the
//! stdlib to hand a ready-to-schedule IO operation to the task table.

use crate::thread::{next_handle, tasks};
use crate::task_table::TaskEntry;

/// Platform-neutral raw socket handle: a Unix fd or a Windows `SOCKET`.
/// The reactor is the only consumer — IO futures obtain theirs through the
/// stdlib's single platform seam (`native/net/async_io_sys.rs`).
#[cfg(unix)]
pub type RawSocketHandle = std::os::fd::RawFd;
/// See the unix variant above.
#[cfg(not(unix))]
pub type RawSocketHandle = u64;

/// What an IO future tells the event loop to watch while parked.
#[derive(Clone, Copy)]
pub struct PollInterest {
    /// The socket to watch for readiness.
    pub socket: RawSocketHandle,
    /// `true` → watch writability (connect / send); `false` → readability
    /// (accept / recv).
    pub write: bool,
}

/// A readiness-driven IO operation living in the task table. The event loop
/// calls [`try_complete`](IoPollable::try_complete) every round and
/// `poll(2)`s [`interest`](IoPollable::interest) while parked.
/// Implementations live in the stdlib's async natives.
pub trait IoPollable: Send {
    /// The fd + direction to park on while the op is pending.
    fn interest(&self) -> PollInterest;
    /// Attempt the operation without blocking. `Some(result)` when finished
    /// (may also raise through the thread's exception slot and return
    /// `Some(0)`); `None` while the fd isn't ready.
    fn try_complete(&mut self) -> Option<i64>;
}

/// Register an IO future and return its `Future<T>` handle. The operation is
/// not attempted until the event loop's first round — use [`register_io_eager`]
/// for an already-ready socket.
pub fn register_io(io: Box<dyn IoPollable>) -> i64 {
    let id = next_handle();
    tasks().lock().insert_io(id, io);
    id
}

/// Like [`register_io`] but attempts the op **once, inline**, before
/// inserting. An already-ready socket settles to `Done` immediately (no
/// `poll(2)` round); only a `WouldBlock` falls back to a pending `Io`. This
/// avoids one round-trip through the scheduler for common fast-path sockets.
pub fn register_io_eager(io: Box<dyn IoPollable>) -> i64 {
    let id = next_handle();
    let entry = crate::coro_scheduler::settle_io(io);
    tasks().lock().insert_settled(id, entry);
    id
}
