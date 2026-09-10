//! The event loop's engine room — IO advancement and the event-queue
//! park. Split from [`crate::coro`] (which owns the `extern "C"` surface
//! and the consume protocol) purely along the "API vs scheduling
//! internals" seam. The coroutine resume round itself lives in the
//! sibling [`crate::coro_round`]; it drives this module's
//! [`advance_io_round`] and settle helpers. Readiness comes from the
//! persistent [`crate::io_poller`] (epoll / kqueue / event ports / IOCP):
//! a park wakes on the exact fds that fired, and [`advance_io_round`]
//! attempts only those — O(ready), never a rescan of every pending fd.

use core::time::Duration;
use std::mem;
use std::panic::{self, AssertUnwindSafe};

use axle_common::lang::exception_name;

use crate::coro::types::ResultDrop;
use crate::coro::{offload, IoPollable};
use crate::coro::{StashedException, THREAD_POLL_TICK};
use crate::io_poller::{disarm, forget_dropped, rearm, Armed};
use crate::lazy_slot::LazySlot;
use crate::os_time::{self, Monotonic};
use crate::thread::{file_into_tasks, next_handle, with_tasks, TaskEntry};
use crate::{exception, io_poller, marshal};

thread_local! {
    /// The IO handles this thread's most recent [`park_with_cap`] found
    /// ready, drained by the next [`advance_io_round`]. Thread-local, not
    /// global: each event-loop thread parks and advances in its own
    /// sequential order, so one thread's ready set never clobbers another's.
    ///
    /// In a [`LazySlot`] rather than held directly, because a `Vec` has a
    /// destructor and a thread-local that must be dropped costs every
    /// binary its floor (see [`crate::lazy_slot`]). [`teardown`] returns
    /// it at the end of the thread body.
    static READY: LazySlot<Vec<i64>> = const { LazySlot::new() };
}

/// Return this thread's ready set. Called by
/// [`crate::thread_teardown::run`]; a thread that never parked has none.
pub(crate) fn teardown() {
    READY.with(|s| s.clear());
}

/// Attempt only the IO futures the last [`park_with_cap`] reported ready.
/// Each is taken out of the table for its (non-blocking) attempt — the loop
/// is the only driver, so nothing else can observe the gap — then either
/// settled to `Done` (its fd disarmed) or re-armed and reinserted
/// (`WouldBlock`, a spurious or partial wakeup). Completion (or a raise
/// through the exception slot) becomes a `Done` entry. Returns `true` when
/// anything completed — the loop's progress signal.
///
/// O(ready): the ready set is the OS event queue's output, not a scan of
/// every pending fd. An empty set (no park since the last drain) is the
/// common no-op path during an active progress burst.
pub(crate) fn advance_io_round() -> bool {
    let ready = READY.with(|s| s.with_existing(mem::take).unwrap_or_default());
    if ready.is_empty() {
        return false;
    }
    // Acquire #1: take each ready IO out of the table (a stale id — already
    // settled or cancelled since the park — is skipped).
    // With no table there is nothing to take, so the round advances nothing
    // and reports no progress — the driver parks and looks again.
    let taken: Vec<(i64, Box<dyn IoPollable>)> = with_tasks(|table| {
        ready
            .into_iter()
            .filter_map(|id| table.remove_io(id).map(|io| (id, io)))
            .collect()
    })
    .unwrap_or_default();
    // Attempt each lock-free (the completion syscall AND the epoll_ctl
    // re-arm/disarm must not be serialised behind the task-table lock), then
    // reinsert all outcomes under a single second acquisition.
    let mut progressed = false;
    let outcomes: Vec<(i64, TaskEntry)> = taken
        .into_iter()
        .map(|(id, io)| {
            let interest = io.interest();
            match settle_io(io) {
                // Spurious / partial: re-arm the oneshot so it fires again.
                TaskEntry::Io(io) => match rearm(id, interest) {
                    Armed::Watching => (id, TaskEntry::Io(io)),
                    // The oneshot is spent and the queue would not take a new
                    // one, so no later round can be told this fd is ready.
                    // Settle it as a raise the awaiter receives instead of
                    // reinserting a future the loop can never advance.
                    Armed::Unwatched => {
                        forget_dropped(interest.socket);
                        marshal::raise(
                            exception_name::ILLEGAL_STATE,
                            "async IO: the event queue dropped this socket's registration",
                        );
                        progressed = true;
                        (id, capture_done(0))
                    }
                },
                // Settled: the fd is done, drop its registration.
                done => {
                    disarm(interest.socket);
                    progressed = true;
                    (id, done)
                }
            }
        })
        .collect();
    // Acquire #2: reinsert / settle all at once (waking waiters).
    file_into_tasks(|table| {
        for (id, entry) in outcomes {
            table.insert_settled(id, entry);
        }
    });
    progressed
}

/// Run one non-blocking attempt on `io` and turn the outcome into a task
/// entry: a completed op (or one that raised through the exception slot)
/// becomes `Done`, a `WouldBlock` stays `Io(io)` for a later round. The
/// single source of the attempt→entry transition — shared by the loop's
/// [`advance_io_round`] and the eager [`crate::coro::register_io_eager`]
/// fast path, so the two can never diverge.
///
/// Must run with NO task-table lock held (the syscall inside
/// `try_complete` must not be serialised behind it).
pub(crate) fn settle_io(mut io: Box<dyn IoPollable>) -> TaskEntry {
    // `try_complete` runs stdlib-native poll code across the `extern "C"` await
    // boundary; it is expected to `raise`, never unwind. A stray panic is
    // funnelled into the same settled exception an ordinary raise produces,
    // rather than let across the boundary (UB) — so the awaiter gets a
    // diagnosable throw either way.
    match panic::catch_unwind(AssertUnwindSafe(|| io.try_complete())) {
        Ok(Some(result)) => capture_done(result),
        Ok(None) => TaskEntry::Io(io),
        Err(_) => {
            marshal::raise(
                exception_name::ILLEGAL_STATE,
                "async IO completion panicked",
            );
            capture_done(0)
        }
    }
}

/// Drain a pending raise from this thread's exception slot into an owned
/// [`StashedException`], or `None` when nothing is pending. A native throw
/// (whose pointer aliases the per-thread placeholder) is snapshotted here —
/// at the only safe moment, before the next throw on this thread overwrites
/// the cell; a user heap exception keeps its independently-owned pointer.
///
/// Shared with [`crate::thread::axle_thread_spawn`]: a spawned worker captures
/// its pending raise the same way the event loop does for a finished coroutine.
pub(crate) fn capture_pending() -> Option<StashedException> {
    // SAFETY: inspects then takes this thread's exception slot; the snapshot
    // reads the placeholder before the slot is cleared. `take_exception_full`
    // reads the class id and pointer and clears in one TLS round-trip (vs. the
    // former class-id-read + take pair), so the snapshot must precede it.
    unsafe {
        if !exception::axle_has_exception() {
            return None;
        }
        let native_message = exception::snapshot_if_native();
        let slot = exception::take_exception_full();
        Some(StashedException {
            ptr: slot.ptr,
            class_id: slot.class_id,
            native_message,
        })
    }
}

/// Wrap an already-computed result into a `Done` entry, draining any raise
/// the producing op left in this thread's exception slot into
/// `Done.exception`. The single point where a result + a pending exception
/// become a settled task entry — shared by [`settle_io`] (the poll path)
/// and [`settle_value`] (the no-poll, already-complete path).
fn capture_done(result: i64) -> TaskEntry {
    TaskEntry::Done {
        result,
        exception: capture_pending(),
        // IO / offload future results carry no `ResultDrop` here (the
        // classification rides `axle_coro_create`, the coroutine path);
        // their cancel-time release is a separate, still-open follow-up.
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

/// Register a future that is **already complete** — the caller resolved it
/// inline (e.g. a write the kernel accepted in full) with no `IoPollable`
/// left to poll. A pending raise is captured into the entry, as in
/// [`crate::coro::register_io_eager`]. Re-exported from `coro` so the
/// stdlib reaches it on the `coro::` path with the other `register_*`.
pub fn register_ready(result: i64) -> i64 {
    let id = next_handle();
    let entry = settle_value(result);
    file_into_tasks(|t| t.insert_settled(id, entry));
    id
}

/// Park when a full round made no progress: `poll(2)` every pending
/// IO fd with a timeout at the nearest timer deadline — the reactor
/// proper. Falls back to a short polling tick when only OS-thread joins are
/// pending (they have no fd to subscribe to); a pending blocking offload
/// instead blocks on its worker pool's completion notify (see
/// [`park_with_cap`], `crate::coro::offload`).
pub(crate) fn park_idle() {
    park_with_cap(None);
}

/// [`park_idle`] capped by an external deadline (`wait_for`).
pub(crate) fn park_idle_until(cap: Monotonic) {
    park_with_cap(Some(cap));
}

/// Hard ceiling on a single park, even when the nearest timer is far off.
/// Caps the worst-case latency before the loop re-checks IO readiness for
/// work registered after this park began (a fresh IO future joins no
/// running `poll(2)`), trading a periodic wakeup for bounded responsiveness.
const MAX_PARK: Duration = Duration::from_millis(50);

fn park_with_cap(cap: Option<Monotonic>) {
    let now = Monotonic::now();
    // A pending offload's worker publishes into its slot and then notifies
    // `offload::wait_for_completion`'s condvar (see `crate::coro::offload`),
    // so when one is outstanding the no-timer fallback can stretch to
    // `MAX_PARK` instead of the short `THREAD_POLL_TICK`: the wait wakes on
    // the real completion well before the cap in the common case. An OS-
    // thread join (`Task<T>`) has no such notify, so it keeps the short
    // polling tick unchanged.
    let has_offload = offload::has_pending();
    let idle_tick = if has_offload {
        MAX_PARK
    } else {
        THREAD_POLL_TICK
    };
    let mut until = match nearest_timer_deadline() {
        Some(d) => d,
        None => now.saturating_add(idle_tick),
    };
    if let Some(cap) = cap {
        until = until.min(cap);
    }
    if until <= now {
        return;
    }
    let timeout = until.saturating_duration_since(now).min(MAX_PARK);
    if !io_poller::has_armed() {
        // No fd to watch — a timer, an offload, or a thread-join is the only
        // pending work; wait on the offload's completion notify or sleep to
        // the nearest deadline.
        if has_offload {
            offload::wait_for_completion(timeout);
        } else {
            os_time::sleep_at_least(timeout);
        }
        return;
    }
    // Block on the event queue; only the fds that fired come back, into READY
    // for the next `advance_io_round`.
    READY.with(|s| s.with(Vec::new, |r| io_poller::wait_ready(timeout, r)));
}

fn nearest_timer_deadline() -> Option<Monotonic> {
    // No table is no deadline: the park then runs to its own cap, which is a
    // bounded wait and never a hang.
    with_tasks(|t| t.nearest_timer()).flatten()
}
