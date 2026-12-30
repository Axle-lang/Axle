//! Readiness-driven IO integration — the reactor side of the scheduler.
//!
//! The event loop drives IO futures by calling [`IoPollable::try_complete`]
//! every round (a cheap non-blocking syscall attempt) and arms
//! [`IoPollable::interest`] with the readiness reactor (see `io_poller`) while
//! parked. Implementations live in the
//! stdlib's async natives; the runtime only schedules.
//!
//! [`register_io`] and [`register_io_eager`] are the entry points for the
//! stdlib to hand a ready-to-schedule IO operation to the task table.

use axle_common::lang::exception_name as exception_class_name;

use crate::coro::types::ResultDrop;
use crate::coro_scheduler::{self, settle_orphaned_io, settle_value, UNWATCHABLE_SOCKET_MESSAGE};
use crate::handle_bind::{mint_handle, HandleOwner};
use crate::io_poller::{arm, forget_dropped, Armed};
use crate::marshal;
use crate::task_table::TaskEntry;
use crate::thread::file_into_tasks;

/// Platform-neutral raw socket handle: a Unix fd or a Windows `SOCKET`.
/// The reactor is the only consumer — IO futures obtain theirs through the
/// stdlib's single platform seam (`native/net/sys/mod.rs`).
#[cfg(unix)]
pub type RawSocketHandle = core::ffi::c_int;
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
    /// How the result is released when the future is given up instead of awaited.
    /// An operation that answers anything it owns says so here, or a wait whose
    /// deadline passes just after it ended leaks what it brought back.
    fn unclaimed(&self) -> ResultDrop {
        ResultDrop::None
    }
}

/// Register an IO wait and return its `Future<T>` handle. The op is not
/// attempted inline; its fd is armed on the [`crate::io_poller`], so the
/// event loop's next park wakes when the socket is ready — use
/// [`register_io_eager`] for an already-ready socket.
pub fn register_io(io: Box<dyn IoPollable>) -> i64 {
    let id = mint_handle(HandleOwner::current());
    let interest = io.interest();
    // Filed before arming, never after: a readiness event naming a handle the
    // table has not yet seen is skipped, and the oneshot registration that
    // carried it is spent.
    file_into_tasks(|t| t.insert_io(id, io));
    if arm(id, interest) == Armed::Unwatched {
        settle_unwatchable(id, interest.socket);
    }
    id
}

/// Turn a future nothing can report ready into a raise its awaiter receives.
///
/// The alternative is to leave it pending, and a pending future no event queue
/// watches is one no round ever attempts again: the program would park to its
/// cap forever with nothing to show for it. Replacing the entry also releases
/// the `IoPollable` it held, so the socket handle is not stranded either.
///
/// A refusal to join a registration already on `socket` means the queue lost
/// the descriptor, so the keys already armed on it are unwatched too — they are
/// settled the way a refused re-arm settles them. A refusal to open a first
/// registration leaves no such keys, and the sweep finds none.
fn settle_unwatchable(id: i64, socket: RawSocketHandle) {
    marshal::raise(
        exception_class_name::ILLEGAL_STATE,
        UNWATCHABLE_SOCKET_MESSAGE,
    );
    let entry = settle_value(0);
    file_into_tasks(|t| t.insert_settled(id, entry));
    settle_orphaned_io(forget_dropped(socket));
}

/// Like [`register_io`] but attempts the op **once, inline**, before
/// registering. An already-ready socket settles to `Done` immediately (no
/// event-loop round, no poller registration); only a `WouldBlock` falls back
/// to a pending `Io` whose fd is armed. This avoids one round-trip through the
/// scheduler for common fast-path sockets.
pub fn register_io_eager(io: Box<dyn IoPollable>) -> i64 {
    let id = mint_handle(HandleOwner::current());
    match coro_scheduler::settle_io(io) {
        // WouldBlock: park it — arm the fd and register as pending.
        TaskEntry::Io(io) => {
            let interest = io.interest();
            file_into_tasks(|t| t.insert_io(id, io));
            if arm(id, interest) == Armed::Unwatched {
                settle_unwatchable(id, interest.socket);
            }
        }
        // Already complete: settle inline, nothing to watch.
        done => file_into_tasks(|t| t.insert_settled(id, done)),
    }
    id
}
