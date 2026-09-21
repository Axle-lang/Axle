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

use std::sync::Arc;

use axle_common::lang::exception_name as exception_class_name;

use crate::coro::{OffloadSlot, StashedException};
use crate::coro_round::run_one_round;
use crate::coro_scheduler::{capture_pending, park_idle, park_idle_until};
use crate::os_time::Monotonic;
use crate::task_table::TaskEntry;
use crate::thread::with_tasks;
use crate::{exception, io_poller, marshal, spawn_args};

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
    Exception(StashedException),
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
        OffloadReady(Arc<OffloadSlot>),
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
            if Monotonic::now() >= *deadline {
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
    })
    // With no table the handle is not one this thread filed, which is the
    // same answer as an absent key — and `Missing` is the loud arm: the
    // consuming verb raises on it rather than returning a fabricated value.
    .unwrap_or(Step::Answer(ConsumeRaw::Missing));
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
        // immediately takes it into an owned `StashedException` — the same
        // capture the scheduler uses for a coroutine's own throw.
        marshal::raise(&class, &message);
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
pub(super) unsafe fn restash_exception(exc: StashedException) {
    // SAFETY: re-stash on the consuming thread. A native throw is rebuilt
    // from its owned capture (the placeholder and the name stash it aliased
    // may have been overwritten since); a heap exception object is
    // independently owned and re-thrown as-is.
    unsafe {
        match &exc.native_capture {
            Some(capture) => exception::restash_native(capture, exc.class_id),
            None => exception::__axle_throw(exc.ptr, exc.class_id),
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
                marshal::raise(
                    exception_class_name::ILLEGAL_STATE,
                    "axle_coro_await: handle is a thread Task — use `.join()`, not `await`",
                );
                return 0;
            }
            Consume::Missing => {
                marshal::raise(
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
        if Monotonic::now() >= deadline {
            return false;
        }
        if !run_one_round() {
            park_idle_until(deadline);
        }
    }
}

/// Drop an unfinished future: the entry is removed and a coroutine's frame is
/// torn down — the shell plus every owned field its `frame_drops` descriptor
/// names. An owned `T[]` field carries no descriptor entry and leaks: that is
/// the remaining cancellation limitation, and what a caller must not "fix" by
/// freeing the frame themselves. Consuming the handle afterwards raises like
/// any double-consume. No-op on a missing handle.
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
    })
    // No table is nothing to remove, which lands on the `None` no-op arm
    // below: a payload this thread cannot reach is leaked rather than freed
    // twice, and that is the direction this default runs.
    .flatten();
    // Lock released. A removed `Coro` frees its frame here; a dropped `Io`
    // releases its resources through its own `Drop` — both handled by `removed`
    // going out of scope. A `Done` result is a payload with no `Drop` of its
    // own: `await` would have consumed it, but `cancel` discards it instead, so
    // its `ResultDrop` releases it here or it leaks.
    //
    // **Every variant is named**, with no wildcard, and that is the point. This
    // match is where a cancelled future's payload is either released or lost,
    // so a variant nobody wrote an arm for is a leak nobody wrote — which is
    // exactly how `Offload` arrived: it carries the same widened `i64` as
    // `Done`, and fell into a `_ => {}` that read as "nothing to do here".
    // Naming them makes the compiler ask the question of the next one.
    match removed {
        Some(TaskEntry::Coro(c)) => spawn_args::teardown_coro_frame(
            c.frame,
            c.frame_size,
            c.frame_drops,
            c.frame_drop_count,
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
            io_poller::disarm(io.interest().socket);
        }
        // The job runs on with nobody to consume it, and its outcome is
        // released by `OffloadSlot`'s `Drop` — by whichever side holds the last
        // `Arc`, which is the worker as often as it is this one. See that impl
        // for why the release cannot live in this arm.
        Some(TaskEntry::Offload(_)) => {}
        // Nothing was removed: a coroutine mid-resume owns its frame for that
        // resume, and a thread is not cancellable. Both were left in the table
        // by the selection above.
        None => {}
        // Nothing but a deadline: the entry *is* the timer, so removing it
        // from the table above is the whole cancellation.
        Some(TaskEntry::Timer { .. }) => {}
        // Unreachable by the selection above, which leaves a thread in place —
        // named rather than folded into a wildcard so that if a thread ever
        // does become cancellable, this is a site the change has to visit.
        Some(TaskEntry::Thread(_)) => {}
    }
}

#[cfg(test)]
mod tests {
    use std::ptr;
    use std::time::{Duration, Instant};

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
        let h = unsafe { axle_thread_spawn(worker, ptr::null_mut()) };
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
                exception::axle_has_exception(),
                "an offload error must raise on the consuming thread"
            );
            exception::axle_take_exception();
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
        assert!(!unsafe { exception::axle_has_exception() });
    }

    /// Cancelling an offload releases the owned pointer its outcome carries.
    ///
    /// This is the `.timeout(ms)` path: the expiry edge calls
    /// `axle_future_cancel` instead of awaiting, so nothing takes the outcome
    /// and nothing transfers ownership to the program. `dnsResolveAsync` and
    /// the async HTTP fetches all resolve to an owned `AxleString`, so without
    /// a release here every timed-out lookup leaks its buffer.
    ///
    /// A real `libc::malloc` block with a destructor that counts, rather than a
    /// string: `ResultDrop::Owned` calls the destructor and then frees, which
    /// makes the release *observable* — a leak is `0`, a double free is `2`.
    /// Both are assertions, and without `OffloadSlot::drop` this reads `0`.
    ///
    /// The wait is what makes it hold for both orderings of the race. The last
    /// `Arc` is dropped by whichever side finishes second — the cancel when the
    /// worker already published, the worker when it publishes into a slot only
    /// it still holds — so the count is polled to a deadline rather than read
    /// once. A leak still fails: the count never moves.
    #[test]
    fn test_cancelling_an_offload_releases_its_owned_result() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        use crate::coro::types::ResultDrop;

        static RELEASED: AtomicUsize = AtomicUsize::new(0);
        extern "C" fn count_release(_ptr: *mut u8) {
            RELEASED.fetch_add(1, Ordering::SeqCst);
        }

        // SAFETY: a plain 8-byte allocation, handed to the outcome as its
        // widened result. `ResultDrop::Owned` frees it with `libc::free`, which
        // is the allocator it came from.
        let block = unsafe { libc::malloc(8) } as i64;
        assert_ne!(block, 0, "the test needs a real allocation to observe");

        let handle = register_offload(move || OffloadOutcome {
            result: block,
            error: None,
            result_drop: ResultDrop::Owned(Some(count_release)),
        });

        // Let the worker publish, so the outcome exists to be discarded. A
        // cancel before publication is the other ordering, covered by the same
        // `Drop` and by the deadline below.
        while !with_tasks(
            |t| matches!(t.get(&handle), Some(TaskEntry::Offload(s)) if s.is_finished()),
        )
        .expect("a live thread always has a task table")
        {
            std::thread::yield_now();
        }

        // SAFETY: `handle` names an offload, never a coroutine being resumed.
        unsafe { axle_future_cancel(handle) };

        let deadline = Instant::now() + Duration::from_secs(5);
        while RELEASED.load(Ordering::SeqCst) == 0 && Instant::now() < deadline {
            std::thread::yield_now();
        }
        assert_eq!(
            RELEASED.load(Ordering::SeqCst),
            1,
            "a cancelled offload's owned result must be released exactly once: \
             0 is the leak this test exists for, 2 is a double free"
        );
    }

    #[test]
    fn test_try_consume_done_entry_is_removed_after_one_consumption() {
        // A `Done` entry is consumed exactly once: the first `try_consume`
        // removes it, so a second attempt on the same handle sees Missing
        // — the double-consume detection the awaiter's `catch` depends on.
        let id = next_handle();
        with_tasks(|t| t.insert_done(id, 5, None, crate::coro::types::ResultDrop::None))
            .expect("a live thread always has a task table");
        assert!(matches!(try_consume(id), Consume::Value(5)));
        assert!(matches!(try_consume(id), Consume::Missing));
    }
}
