//! Coroutine consumption verbs — the `await` side of the event loop.
//!
//! Three `extern "C"` entry points:
//!
//! | Symbol | Behaviour |
//! |---|---|
//! | `axle_coro_await` | Drive the event loop until `handle` resolves; return the widened result. |
//! | `axle_future_wait_for` | Drive until resolved **or** deadline hit; `true` = resolved. |
//! | `axle_future_cancel` | Drop an unfinished future; frame shell freed. |
//!
//! [`axle_future_is_done`] (the non-driving readiness peek) lives in `mod.rs`
//! because it is also called from `axle_coro_create`'s re-entry guard path.

use axle_common::lang::exception_name as exception_class_name;
use std::time::Instant;

use crate::coro_round::run_one_round;
use crate::coro_scheduler::{capture_pending, park_idle, park_idle_until};
use crate::task_table::TaskEntry;
use crate::thread::with_tasks;

/// Outcome of one consumption attempt on a handle.
#[derive(Debug)]
pub(super) enum Consume {
    Value(i64),
    Pending,
    Missing,
    WrongVerb,
}

/// Outcome of one *non-restashing* consumption attempt — the join
/// collector's variant of [`Consume`]. A completed-with-exception handle
/// hands the captured [`crate::coro::StashedException`] back to the caller
/// instead of immediately restashing it onto the live thread slot, so a
/// caller driving several handles (`Async::all`) can defer the restash
/// until it knows which exception is first **by array order**, not by
/// settle order.
pub(super) enum ConsumeRaw {
    Value(i64),
    Exception(crate::coro::StashedException),
    Pending,
    Missing,
    WrongVerb,
}

/// Non-blocking, non-restashing consumption attempt — the shared core
/// [`try_consume`] and the join collector (`join.rs`) both drive.
pub(super) fn try_consume_raw(handle: i64) -> ConsumeRaw {
    // A ready offload is drained OUTSIDE the table borrow: `slot.take()` +
    // `raise` + `capture_pending` must not run while the table is held. So the
    // table work returns either a final answer or the removed offload slot.
    enum Step {
        Answer(ConsumeRaw),
        OffloadReady(std::sync::Arc<crate::coro::OffloadSlot>),
    }
    let step = with_tasks(|map| match map.get(&handle) {
        Some(TaskEntry::Done { .. }) => {
            // `await` consumes `result` — ownership transfers to the caller,
            // which frees it. `result_drop` only matters on the *cancel*
            // path (`axle_future_cancel`), so ignore it here.
            let Some(TaskEntry::Done {
                result, exception, ..
            }) = map.remove(&handle)
            else {
                return Step::Answer(ConsumeRaw::Missing);
            };
            Step::Answer(match exception {
                Some(exc) => ConsumeRaw::Exception(exc),
                None => ConsumeRaw::Value(result),
            })
        }
        Some(TaskEntry::Timer { deadline }) => {
            if Instant::now() >= *deadline {
                map.remove(&handle);
                Step::Answer(ConsumeRaw::Value(0))
            } else {
                Step::Answer(ConsumeRaw::Pending)
            }
        }
        Some(TaskEntry::Offload(slot)) => {
            if !slot.is_finished() {
                return Step::Answer(ConsumeRaw::Pending);
            }
            let Some(TaskEntry::Offload(slot)) = map.remove(&handle) else {
                return Step::Answer(ConsumeRaw::Missing);
            };
            Step::OffloadReady(slot)
        }
        Some(TaskEntry::Io(_)) | Some(TaskEntry::Coro(_)) => Step::Answer(ConsumeRaw::Pending),
        Some(TaskEntry::Thread(_)) => Step::Answer(ConsumeRaw::WrongVerb),
        None => Step::Answer(ConsumeRaw::Missing),
    });
    let slot = match step {
        Step::Answer(c) => return c,
        Step::OffloadReady(slot) => slot,
    };
    let Some(outcome) = slot.take() else {
        // `is_finished()` was observed true under the same borrow just above,
        // and a slot is published at most once (see `crate::coro::OffloadSlot`)
        // — unreachable in practice. Answer like a vanished handle.
        return ConsumeRaw::Missing;
    };
    if let Some((class, message)) = outcome.error {
        // `marshal::raise` arms this thread's exception slot; `capture_pending`
        // immediately snapshots it into an owned `StashedException` — the same
        // capture the scheduler uses for a coroutine's own throw.
        crate::marshal::raise(&class, &message);
        return match capture_pending() {
            Some(exc) => ConsumeRaw::Exception(exc),
            // `raise` arms the slot only for a class the codegen registry
            // knows; an offload closure that named an unregistered class leaves
            // it un-armed. Surface the raw result rather than panic across the
            // `extern "C"` await boundary (CONV-023).
            None => ConsumeRaw::Value(outcome.result),
        };
    }
    ConsumeRaw::Value(outcome.result)
}

/// Restash a captured exception onto the calling thread's live slot — the
/// single-await path's immediate-restash step, factored out so the join
/// collector can defer the same operation until it has picked the
/// first-by-order exception.
///
/// # Safety
///
/// Must run on the thread that will next poll `axle_has_exception` (the
/// consuming/awaiting thread) — mirrors the contract `try_consume` already
/// relied on inline.
pub(super) unsafe fn restash_exception(exc: crate::coro::StashedException) {
    // SAFETY: re-stash on the consuming thread. A native throw is rebuilt
    // from its owned message snapshot (the placeholder it aliased may have
    // been overwritten since capture); a heap exception object is
    // independently owned and re-thrown as-is.
    unsafe {
        match &exc.native_message {
            Some(bytes) => crate::exception::restash_native(bytes, exc.class_id),
            None => crate::exception::__axle_throw(exc.ptr, exc.class_id),
        }
    }
}

/// Non-blocking consumption attempt. Returns:
/// - `Value(v)` when the handle has a ready result to hand off.
/// - `Pending` when the handle exists but isn't ready.
/// - `Missing` when the handle is absent (unknown or already consumed).
/// - `WrongVerb` when the handle belongs to an OS thread (must use `.join()`).
pub(super) fn try_consume(handle: i64) -> Consume {
    match try_consume_raw(handle) {
        ConsumeRaw::Value(v) => Consume::Value(v),
        // SAFETY: the single-await path restashes immediately — this
        // thread is about to poll `axle_has_exception` right after.
        ConsumeRaw::Exception(exc) => {
            unsafe { restash_exception(exc) };
            Consume::Value(0)
        }
        ConsumeRaw::Pending => Consume::Pending,
        ConsumeRaw::Missing => Consume::Missing,
        ConsumeRaw::WrongVerb => Consume::WrongVerb,
    }
}

/// Drive the event loop until `handle` resolves and return its widened result.
/// One-shot; wrong-verb (thread) and consumed handles raise
/// `IllegalStateException`.
///
/// # Safety
///
/// `handle` must come from [`super::axle_coro_create`] /
/// [`super::axle_timer_create`] / [`crate::coro::register_io`].
#[no_mangle]
pub unsafe extern "C" fn axle_coro_await(handle: i64) -> i64 {
    loop {
        match try_consume(handle) {
            Consume::Value(v) => return v,
            Consume::WrongVerb => {
                crate::marshal::raise(
                    exception_class_name::ILLEGAL_STATE,
                    "axle_coro_await: handle is a thread Task — use `.join()`, not `await`",
                );
                return 0;
            }
            Consume::Missing => {
                crate::marshal::raise(
                    exception_class_name::ILLEGAL_STATE,
                    "axle_coro_await: unknown or already-awaited handle",
                );
                return 0;
            }
            Consume::Pending => {}
        }
        if !run_one_round() {
            park_idle();
        }
    }
}

/// Drive the event loop until `handle` resolves or `ms` milliseconds elapse.
/// `true` = resolved (a subsequent [`axle_coro_await`] returns instantly);
/// `false` = deadline hit, handle untouched.
///
/// # Safety
///
/// Same contract as [`axle_coro_await`].
#[no_mangle]
pub unsafe extern "C" fn axle_future_wait_for(handle: i64, ms: i64) -> bool {
    let deadline = super::saturating_deadline(ms);
    loop {
        if super::axle_future_is_done(handle) {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        if !run_one_round() {
            park_idle_until(deadline);
        }
    }
}

/// Drop an unfinished future: the entry is removed and a coroutine's frame
/// shell is freed (field contents are not destructed — the documented
/// cancellation limitation). Consuming the handle afterwards raises like any
/// double-consume. No-op on a missing handle.
///
/// # Safety
///
/// `handle` must not be a coroutine currently being resumed.
#[no_mangle]
pub unsafe extern "C" fn axle_future_cancel(handle: i64) {
    // Decide and remove under the lock, then release it *before* tearing the
    // frame down: the teardown frees owned strings + the frame shell (libc
    // calls that must not run under the task-table lock), and the table is
    // never observed mid-cancel. A coroutine being resumed right now owns its
    // frame for the duration of that resume — leave it so the scheduler, not
    // the cancel, frees it exactly once. A thread cannot be cancelled — leave
    // it untouched.
    let removed = with_tasks(|table| match table.get(&handle) {
        // A coroutine being resumed owns its frame for that resume; a thread
        // cannot be cancelled. Leave either in place (remove nothing) — the
        // `None` flows to the no-op arm below, same as the former early return.
        Some(TaskEntry::Coro(c)) if c.running => None,
        Some(TaskEntry::Thread(_)) => None,
        _ => table.remove(&handle),
    });
    // Lock released. A removed `Coro` frees its frame here; a dropped `Io`
    // releases its resources through its own `Drop`, a detached offload runs
    // on with nobody to consume it — all handled by `removed` going out of
    // scope. A `Done` result is the one payload with no `Drop`: `await`
    // would have consumed it, but `cancel` discards it instead, so its
    // `ResultDrop` releases it here or it leaks.
    match removed {
        Some(TaskEntry::Coro(c)) => crate::thread::teardown_coro_frame(
            c.frame,
            c.frame_size,
            c.owned_str_offsets,
            c.owned_str_count,
        ),
        Some(TaskEntry::Done {
            result,
            result_drop,
            exception,
            ..
        }) => {
            // SAFETY: the entry was removed from the table under the lock
            // just above, so this is the only call that will ever observe
            // `result` — no `await` and no second `cancel` can race it.
            // `ResultDrop::release` no-ops on `ResultDrop::None` (a plain
            // value, or a result kind not yet classified this way).
            unsafe { result_drop.release(result) };
            // A resolved-with-exception future that is cancelled instead of
            // awaited discards its captured throw — no `await` will consume
            // and free it. Free the object here so it does not leak.
            if let Some(exc) = exception {
                // SAFETY: the entry is removed and never re-stashed; this is
                // the abandoned capture's sole owner.
                unsafe { exc.discard() };
            }
        }
        Some(TaskEntry::Io(io)) => {
            // A pending IO op is cancelled: drop its poller registration
            // before the `IoPollable` box drops, so the fd is disarmed (and a
            // later reuse of that fd number re-arms cleanly). The box's own
            // `Drop` then releases the op's resources.
            crate::io_poller::disarm(io.interest().socket);
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::coro::{register_offload, OffloadOutcome};
    use crate::thread::{axle_thread_spawn, next_handle};

    #[test]
    fn test_try_consume_missing_handle_returns_missing() {
        // A handle nothing ever registered (well outside every other
        // test's range) must be reported as Missing, not Pending — the
        // caller's error path (double-consume / unknown handle) depends
        // on telling the two apart.
        assert!(matches!(try_consume(i64::MAX - 5), Consume::Missing));
    }

    #[test]
    fn test_try_consume_thread_entry_reports_wrong_verb_and_leaves_it_registered() {
        extern "C" fn worker(_: *mut u8) -> i64 {
            7
        }
        // SAFETY: `worker` is valid for the spawned thread's lifetime; no
        // argument pointer is passed.
        let h = unsafe { axle_thread_spawn(worker, std::ptr::null_mut()) };
        assert!(matches!(try_consume(h), Consume::WrongVerb));
        // A failed consumption attempt must not remove the entry — a real
        // `.join()` via `axle_thread_await` must still succeed afterwards.
        assert_eq!(unsafe { crate::thread::axle_thread_await(h) }, 7);
    }

    #[test]
    fn test_try_consume_offload_error_raises_and_returns_zero() {
        // An offload job that fails must surface as a raised exception on
        // the *consuming* thread (the worker's own exception slot dies
        // with it) and hand back 0, not the error swallowed silently.
        let h = register_offload(|| {
            OffloadOutcome::err("std/io::IOException", "disk read failed".to_string())
        });
        // Drive the offload to completion the same way `axle_coro_await`
        // would (poll until the pool worker publishes).
        loop {
            match try_consume(h) {
                Consume::Value(v) => {
                    assert_eq!(v, 0);
                    break;
                }
                Consume::Pending => std::thread::yield_now(),
                other => panic!("unexpected outcome before completion: {other:?}"),
            }
        }
        // SAFETY: a read-only poll immediately followed by the clearing
        // take — the same pattern every other exception-path test uses.
        unsafe {
            assert!(
                crate::exception::axle_has_exception(),
                "an offload error must raise on the consuming thread"
            );
            crate::exception::axle_take_exception();
        }
    }

    #[test]
    fn test_try_consume_offload_success_returns_value_without_raising() {
        let h = register_offload(|| OffloadOutcome::ok(77));
        loop {
            match try_consume(h) {
                Consume::Value(v) => {
                    assert_eq!(v, 77);
                    break;
                }
                Consume::Pending => std::thread::yield_now(),
                other => panic!("unexpected outcome before completion: {other:?}"),
            }
        }
        // SAFETY: read-only poll of this thread's exception slot.
        assert!(!unsafe { crate::exception::axle_has_exception() });
    }

    #[test]
    fn test_try_consume_done_entry_is_removed_after_one_consumption() {
        // A `Done` entry is consumed exactly once: the first `try_consume`
        // removes it, so a second attempt on the same handle sees Missing
        // — the double-consume detection the awaiter's `catch` depends on.
        let id = next_handle();
        with_tasks(|t| t.insert_done(id, 5, None, crate::coro::types::ResultDrop::None));
        assert!(matches!(try_consume(id), Consume::Value(5)));
        assert!(matches!(try_consume(id), Consume::Missing));
    }
}
