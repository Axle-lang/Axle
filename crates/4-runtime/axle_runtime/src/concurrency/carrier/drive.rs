//! Every consuming wait on a handle: park when the caller is a task, drive the
//! loop when it is a plain frame.
//!
//! The dispatch is [`wait_consumed`]'s — the one consuming wait every verb
//! shares, `await` on a task handle and the coroutine engine's own
//! `axle_coro_await` alike — and [`axle_coro_wait_for`] is the same choice
//! bounded by a deadline. A frame running on a task's stack parks the task — on
//! the handle, and for `wait_for` on the deadline too ([`crate::task_side`]) —
//! and the carrier frame below it drives. A loop of its own there would run the
//! carrier's other tasks above it, and a wait cannot return before every frame
//! above it has.
//!
//! A frame with no task to park — `main`, an OS thread's body, a carrier — asks
//! the loop for progress instead, and parks the thread only when a step advances
//! nothing. It is what leaves `main` a carrier without the runtime taking the
//! entry point over — see the parent module's "One verb, two sides of the
//! switch". The step is the carrier's full one ([`super::run_step`]): the
//! coroutine round *and* one stackful task, because a suspension's `__pend`
//! slot can hold a `Future<T>` handle whose entry only that task half drains.
//! Such a loop may run inside a resume — an unsegmented `f.timeout(ms)` or a
//! ternary `await` stays inline in the machine's body — which is safe because
//! the step trades each task's own `RESUMING` / `PARK_DEP` with the thread's
//! cells at the switch ([`crate::task::context_state::ContextState`]).
//!
//! The waits live here, above both the coroutine engine and the task side,
//! because the choice between them is the carrier's: what each verb asks of a
//! handle is the engine's ([`crate::coro::consume`]), and how a task parks is
//! the task side's, so neither names the other or this module.

use crate::coro::consume::consume_or_raise;
use crate::coro::{axle_coro_is_done, saturating_deadline};
use crate::coro_scheduler::{park_idle, park_idle_until};
use crate::os_time::Monotonic;
use crate::refusal::{self, Door, Refusal};
use crate::task::tcb::current_task;
use crate::task_side::{park_on, park_until};
use crate::task_table::TaskEntry;
use crate::thread::with_tasks;

use super::run_step;

/// Wait until `handle` resolves and return its widened result — the one
/// consuming wait both `await` entries share. A task parks; a frame with no
/// task to park drives this thread's loop (see the module header).
///
/// A task this thread lent and no peer has taken yet is taken back first and
/// run here ([`crate::loan::take_back`]): the waiter has nothing to do until
/// the result exists, so waiting for a peer — or for the reclaim grace — would
/// only add their latency to it. The trade is that the task then runs on the
/// awaiter's carrier rather than spreading; tasks spawned and not yet awaited
/// still go to whichever peer takes them.
pub(crate) fn wait_consumed(handle: i64) -> i64 {
    crate::loan::take_back(handle);
    if current_task().is_some() {
        park_on(handle)
    } else {
        drive_until_consumed(handle)
    }
}

/// Whether this frame's thread holds anything its loop could advance: it is a
/// carrier of the pool, its table holds an unsettled row, or something is on
/// its way to its inbox. A plain frame that sleeps drives its loop through the
/// pause only then ([`drive_until`]); one that holds nothing sleeps the thread,
/// which a loop with nothing to wake it would only interrupt at its poll tick.
pub(crate) fn frame_has_work() -> bool {
    crate::carrier_registry::peek_carrier().is_some()
        || crate::thread::holds_unsettled_rows()
        || crate::inbox::has_outstanding()
}

/// Run this thread's loop until `deadline` — the pause of a plain frame whose
/// thread carries tasks.
///
/// A plain sleep there would hold every task of this carrier's table for the
/// whole pause, and a frame that polls a flag those tasks set between sleeps
/// would wait for ever on a carrier with no peer to run them.
pub(crate) fn drive_until(deadline: Monotonic) {
    while Monotonic::now() < deadline {
        if !run_step() {
            park_idle_until(deadline);
        }
    }
}

/// Run this thread's carrier step until `handle` resolves, and return its
/// widened result — the wait of a frame with no task to park, which is
/// therefore the carrier of whatever it runs.
fn drive_until_consumed(handle: i64) -> i64 {
    loop {
        if let Some(value) = consume_or_raise(handle) {
            return value;
        }
        if !run_step() {
            park_idle();
        }
    }
}

/// Wait for the task `handle` names and return its widened result — the single
/// consuming door for every task handle, whatever backing the entry holds.
///
/// Which of the two waits this is depends on what the calling thread is, not on
/// how the handle was minted — see the module header. A thread handle is not a
/// task: it raises `IllegalStateException` and leaves the entry in place, its
/// verb being `.join()`.
///
/// # Safety
///
/// `handle` must have been returned by `axle_task_spawn`, or by another
/// runtime entry that files a task this carrier can run.
#[no_mangle]
pub unsafe extern "C" fn axle_await(handle: i64) -> i64 {
    wait_consumed(handle)
}

/// Wait until `handle` resolves and return its widened result — the coroutine
/// engine's own await. One-shot; wrong-verb (thread) and consumed handles raise
/// `IllegalStateException`.
///
/// # Safety
///
/// `handle` must come from `axle_coro_create` / `axle_timer_create` /
/// [`crate::coro::register_io`].
#[no_mangle]
pub unsafe extern "C" fn axle_coro_await(handle: i64) -> i64 {
    wait_consumed(handle)
}

/// Wait until `handle` resolves or `ms` milliseconds elapse. `true` = resolved
/// (a subsequent consume returns instantly); `false` = deadline hit, handle
/// untouched — the caller cancels it, which for a stackful task means it stops
/// waiting while the task runs on (`axle_coro_cancel`).
///
/// Every kind a `Future<T>` can be backed by waits here. An OS thread is not a
/// future: it raises `IllegalStateException` and answers `true`, which keeps the
/// caller on the consume edge where the raise rides the post-call channel —
/// `false` would take the expiry edge and overwrite it with a
/// `TimeoutException`.
///
/// # Safety
///
/// Same contract as [`axle_coro_await`].
#[no_mangle]
pub unsafe extern "C" fn axle_coro_wait_for(handle: i64, ms: i64) -> bool {
    let is_thread = with_tasks(|t| match t.row(handle) {
        Some(TaskEntry::Thread(_)) => true,
        Some(TaskEntry::Stackful(_))
        | Some(TaskEntry::OnLoan)
        | Some(TaskEntry::Coro(_))
        | Some(TaskEntry::Done { .. })
        | Some(TaskEntry::Timer { .. })
        | Some(TaskEntry::Io(_))
        | Some(TaskEntry::Offload(_))
        | Some(TaskEntry::Handoff { .. })
        | None => false,
    })
    .unwrap_or(false);
    if is_thread {
        refusal::raise(Door::Timeout, Refusal::ThreadHandle);
        return true;
    }
    let deadline = saturating_deadline(ms);
    if current_task().is_some() {
        return park_until(handle, deadline);
    }
    loop {
        // SAFETY: a read-only peek; any `i64` is acceptable input.
        if unsafe { axle_coro_is_done(handle) } {
            return true;
        }
        if Monotonic::now() >= deadline {
            return false;
        }
        if !run_step() {
            park_idle_until(deadline);
        }
    }
}
