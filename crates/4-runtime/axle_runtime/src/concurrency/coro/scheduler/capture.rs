//! Completion capture: turning an IO attempt, an inline result or a pending
//! raise into the settled [`TaskEntry`] the awaiter later consumes.
//!
//! Entry: a result and whatever the producing op left in this thread's
//! exception slot. Exit: a `Done` entry owning both, with the slot drained.

use std::panic::{self, AssertUnwindSafe};

use axle_common::lang::exception_name;

use crate::coro::types::ResultDrop;
use crate::coro::{IoPollable, StashedException};
use crate::task_table::TaskEntry;
use crate::{exception, marshal};

use super::messages::COMPLETION_PANICKED_MESSAGE;

/// Run one non-blocking attempt on `io` and turn the outcome into a task
/// entry: a completed op (or one that raised through the exception slot)
/// becomes `Done`, a `WouldBlock` stays `Io(io)` for a later round. The
/// single source of the attempt→entry transition — shared by the loop's
/// [`advance_io_round`] and the eager [`crate::coro::register_io_eager`]
/// fast path, so the two can never diverge.
///
/// Must run with this thread's task table released (the syscall inside
/// `try_complete` must not run with the borrow held).
pub(crate) fn settle_io(mut io: Box<dyn IoPollable>) -> TaskEntry {
    // A panic must not unwind across the `extern "C"` await boundary.
    match panic::catch_unwind(AssertUnwindSafe(|| io.try_complete())) {
        Ok(Some(result)) => capture_done(result),
        Ok(None) => TaskEntry::Io(io),
        Err(_) => {
            marshal::raise(exception_name::ILLEGAL_STATE, COMPLETION_PANICKED_MESSAGE);
            capture_done(0)
        }
    }
}

/// Drain a pending raise from this thread's exception slot into an owned
/// [`StashedException`], or `None` when nothing is pending. A native throw
/// (whose pointer aliases the per-thread placeholder) is captured here — at
/// the only safe moment, before the next throw on this thread overwrites the
/// cells it reads; a user heap exception keeps its independently-owned
/// pointer.
///
/// Shared with [`crate::thread::axle_thread_spawn`]: a spawned worker captures
/// its pending raise the same way the event loop does for a finished coroutine.
pub(crate) fn capture_pending() -> Option<StashedException> {
    // SAFETY: inspects then takes this thread's exception slot; the capture
    // reads the placeholder and the name stash before the slot is cleared.
    // `take_exception_full` reads the class id and pointer and clears in one
    // TLS round-trip, so the capture must precede it.
    unsafe {
        if !exception::axle_has_exception() {
            return None;
        }
        let native_capture = exception::capture_native();
        let slot = exception::take_exception_full();
        Some(StashedException {
            ptr: slot.ptr,
            class_id: slot.class_id,
            native_capture,
        })
    }
}

/// Wrap an already-computed result into a `Done` entry, draining any raise
/// the producing op left in this thread's exception slot into
/// `Done.exception`. The single point where a result + a pending exception
/// become a settled task entry — shared by [`settle_io`] (the poll path)
/// and [`settle_value`] (the no-poll, already-complete path).
pub(super) fn capture_done(result: i64) -> TaskEntry {
    TaskEntry::Done {
        result,
        exception: capture_pending(),
        // IO / offload future results carry no `ResultDrop`: the
        // classification rides `axle_coro_create`, the coroutine path.
        result_drop: ResultDrop::None,
    }
}

/// Settle a future that completed without an `IoPollable` to poll — the
/// caller already did the work inline and holds the result. Captures a
/// pending raise exactly as [`settle_io`] does, so a synchronously-resolved
/// op carries its exception identically to a reactor-resolved one.
pub(crate) fn settle_value(result: i64) -> TaskEntry {
    capture_done(result)
}
