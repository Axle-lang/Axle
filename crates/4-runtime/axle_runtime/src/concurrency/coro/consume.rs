//! Coroutine consumption verbs — what a wait asks of a handle, and the cancel.
//!
//! One `extern "C"` entry point here, `axle_coro_cancel`: drop an unfinished
//! future, or stop waiting on a live task. The two waits the engine exports,
//! `axle_coro_await` and `axle_coro_wait_for`, choose between parking a task and
//! driving the loop, which is the carrier's choice to make — they live in
//! `crate::carrier`'s `drive`, and every one of them asks its question of a
//! handle through [`consume_or_raise`].
//!
//! [`axle_coro_is_done`](super::axle_coro_is_done) (the non-driving readiness
//! peek) lives in `create.rs`, beside the create entry; `axle_coro_wait_for`
//! builds both of its waits on it.

use std::sync::Arc;

use crate::coro::{OffloadSlot, StashedException};
use crate::os_time::Monotonic;
use crate::refusal::{self, Door, Refusal};
use crate::resume_cells::CANCEL_REQUESTS;
use crate::task::tcb::current_task_handle;
use crate::task_table::TaskEntry;
use crate::thread::with_tasks;
use crate::{io_poller, spawn_args};

/// Outcome of one consumption attempt on a handle.
#[derive(Debug)]
pub(crate) enum Consume {
    Value(i64),
    Pending,
    Missing,
    WrongVerb,
    /// The handle is the running task's own: its block is out of the table
    /// because it is the one running, and waiting on it would never end.
    OwnHandle,
}

/// Outcome of one *non-restashing* consumption attempt — the join
/// collector's variant of [`Consume`]. A completed-with-exception handle
/// hands the captured [`crate::coro::StashedException`] back to the caller
/// instead of immediately restashing it onto the live thread slot, so a
/// caller driving several handles (`Async::all`) can defer the restash
/// until it knows which exception is first **by array order**, not by
/// settle order.
pub(crate) enum ConsumeRaw {
    Value(i64),
    Exception(StashedException),
    Pending,
    Missing,
    WrongVerb,
    OwnHandle,
}

/// Non-blocking, non-restashing consumption attempt — the shared core
/// [`try_consume`] and the join collector (`join.rs`) both drive.
pub(crate) fn try_consume_raw(handle: i64) -> ConsumeRaw {
    // A ready offload is drained OUTSIDE the table borrow: `slot.take()` +
    // `raise` + `capture_pending` must not run while the table is held. So the
    // table work returns either a final answer or the removed offload slot.
    enum Step {
        Answer(ConsumeRaw),
        OffloadReady(Arc<OffloadSlot>),
    }
    let step = with_tasks(|map| match map.row(handle) {
        Some(TaskEntry::Done { .. }) => {
            // `await` consumes `result` — ownership transfers to the caller,
            // which frees it. `result_drop` only matters on the *cancel*
            // path (`axle_coro_cancel`), so ignore it here.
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
        // Registered, not settled: the carrier advances it, never this peek.
        Some(TaskEntry::Io(_))
        | Some(TaskEntry::Coro(_))
        | Some(TaskEntry::Stackful(_))
        // Out on loan: a peer is running it, and only the result it posts home
        // turns this row into the `Done` this peek is looking for.
        | Some(TaskEntry::OnLoan)
        | Some(TaskEntry::Handoff { .. }) => Step::Answer(ConsumeRaw::Pending),
        Some(TaskEntry::Thread(_)) => Step::Answer(ConsumeRaw::WrongVerb),
        // The one task whose block is out of the table while a verb runs on
        // this thread is the task running the verb: no wait on a task's stack
        // drives a loop that could run another one above it.
        None if current_task_handle() == Some(handle) => Step::Answer(ConsumeRaw::OwnHandle),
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
    // Armed and captured on this thread, outside the table borrow — the same
    // `into_parts` the handoff drain uses.
    let (result, exception, _result_drop) = outcome.into_parts();
    match exception {
        Some(exc) => ConsumeRaw::Exception(exc),
        // `marshal::raise` arms the slot only for a class the codegen registry
        // knows; an offload closure that named an unregistered class leaves it
        // un-armed. Surface the raw result rather than panic across the
        // `extern "C"` await boundary (CONV-023).
        None => ConsumeRaw::Value(result),
    }
}

/// Non-blocking consumption attempt. Returns:
/// - `Value(v)` when the handle has a ready result to hand off.
/// - `Pending` when the handle exists but isn't ready.
/// - `Missing` when the handle is absent (unknown, already consumed, or a task
///   whose awaiter gave up on it).
/// - `WrongVerb` when the handle belongs to an OS thread (must use `.join()`).
/// - `OwnHandle` when the handle is the running task's own.
pub(crate) fn try_consume(handle: i64) -> Consume {
    match try_consume_raw(handle) {
        ConsumeRaw::Value(v) => Consume::Value(v),
        // SAFETY: the single-await path restashes immediately — this
        // thread is about to poll `axle_has_exception` right after.
        ConsumeRaw::Exception(exc) => {
            unsafe { exc.restash() };
            Consume::Value(0)
        }
        ConsumeRaw::Pending => Consume::Pending,
        ConsumeRaw::Missing => Consume::Missing,
        ConsumeRaw::WrongVerb => Consume::WrongVerb,
        ConsumeRaw::OwnHandle => Consume::OwnHandle,
    }
}

/// One `await` attempt, with its refusals raised: `Some(value)` when the
/// handle settled — its raise, if it carried one, re-stashed on this thread —
/// or when it was refused and `IllegalStateException` is now pending, and
/// `None` while it is still pending.
///
/// Every loop that waits on a handle asks through here: the thread's own
/// drive, the task's park and the coroutine engine's await ask the same
/// question and differ only in what they do while the answer is `None`. All
/// three serve the one construct `await`, so the door is not a parameter.
pub(crate) fn consume_or_raise(handle: i64) -> Option<i64> {
    let reason = match try_consume(handle) {
        Consume::Value(value) => return Some(value),
        Consume::Pending => return None,
        Consume::WrongVerb => Refusal::ThreadHandle,
        Consume::Missing => Refusal::UnknownHandle,
        Consume::OwnHandle => Refusal::OwnHandle,
    };
    refusal::raise(Door::Await, reason);
    Some(0)
}

/// Drop an unfinished future: the entry is removed and a coroutine's frame is
/// torn down — the shell plus every owned field its `frame_drops` descriptor
/// names. An owned `T[]` local of an `async fn` has an `ASYNC_DROP_ARRAY` entry
/// naming the release codegen emitted for its shape, so it is released with the
/// rest; an entry naming no function leaks the array. A caller must not free the
/// frame itself to compensate. A join
/// frame's descriptor names its collector, whose release cancels the children
/// it has not collected. Consuming the handle afterwards raises like any
/// double-consume. No-op on a missing handle.
///
/// A stackful task — here or out on loan — owns a stack and may hold a lock, so
/// cancelling it only stops waiting on it
/// ([`crate::task_table::TaskTable::abandon`]): the task runs to its end and
/// its outcome is released, not filed — through the release its spawn named
/// (`axle_task_spawn_releasing`), and leaked, never freed twice, when it named
/// none. A thread is left in place.
///
/// The release `match` has no wildcard: a variant with no arm would be a leak
/// nobody wrote.
///
/// A coroutine the round is holding is not cancelled here: its frame is out with
/// the resume loop, so the request is recorded on its row and the round honours
/// it when it settles the machine ([`crate::coro_round`]).
///
/// # Safety
///
/// The runtime tables are this thread's own; no pointer argument is dereferenced.
#[no_mangle]
pub unsafe extern "C" fn axle_coro_cancel(handle: i64) {
    // Decide and remove under the borrow, then release it *before* tearing the
    // frame down: the teardown frees owned strings + the frame shell, and a
    // libc call must not run with this thread's table borrowed.
    let removed = with_tasks(|table| {
        // A coroutine in the round's hands owns its frame until the round
        // settles it: the cancel is recorded on the row and the round honours
        // it there, rather than dropping it on the floor.
        if let Some(TaskEntry::Coro(c)) = table.get_mut(&handle) {
            if c.running {
                c.cancel_requested = true;
                CANCEL_REQUESTS.with(|n| n.set(n.get().wrapping_add(1)));
                return None;
            }
        }
        match table.get(&handle) {
            // A thread cannot be cancelled. Leave it in place: the `None` flows to
            // the no-op arm below.
            Some(TaskEntry::Thread(_)) => None,
            // A task's stack and row belong to the carrier, and out on loan the
            // block is a peer's: the row stays for the outcome the task still
            // settles, and abandoning it is what turns that outcome into a release.
            Some(TaskEntry::Stackful(_)) | Some(TaskEntry::OnLoan) => {
                table.abandon(handle);
                None
            }
            Some(TaskEntry::Coro(_))
            | Some(TaskEntry::Done { .. })
            | Some(TaskEntry::Timer { .. })
            | Some(TaskEntry::Io(_))
            | Some(TaskEntry::Offload(_))
            | Some(TaskEntry::Handoff { .. }) => table.remove(&handle),
            None => None,
        }
    })
    // No table is nothing to remove, which lands on the `None` no-op arm
    // below: a payload this thread cannot reach is leaked rather than freed
    // twice, and that is the direction this default runs.
    .flatten();
    // A `Done` payload has no `Drop`, so its `ResultDrop` releases it here.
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
            // SAFETY: the entry was removed from the table under the borrow
            // just above, so this is the only call that will ever observe
            // `result` — no `await` and no second `cancel` can race it.
            // `ResultDrop::release` no-ops on `ResultDrop::None` (a scalar
            // result, or a shape the classification does not cover).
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
            // Per key, not per descriptor: a task parked on the same fd keeps
            // its registration. Disarmed before the box drops, so a reused fd
            // number re-arms cleanly.
            io_poller::disarm_key(handle, io.interest().socket);
        }
        // Released by `OffloadSlot`'s `Drop`, on whichever side holds the last
        // `Arc` — often the worker; see that impl.
        Some(TaskEntry::Offload(_)) => {}
        // As above; the kick left on the inbox finds no row and is dropped.
        Some(TaskEntry::Handoff { .. }) => {}
        // Nothing was removed: a coroutine in the round's hands has the request
        // recorded for it, a thread is not cancellable, and a task was abandoned
        // in place.
        None => {}
        // Nothing but a deadline: the entry *is* the timer, so removing it
        // from the table above is the whole cancellation.
        Some(TaskEntry::Timer { .. }) => {}
        // Unreachable by the selection above, which leaves a thread in place and
        // abandons a task rather than removing it — named rather than folded into
        // a wildcard, so a change to either is a site the compiler sends here.
        Some(TaskEntry::Stackful(_)) | Some(TaskEntry::OnLoan) | Some(TaskEntry::Thread(_)) => {}
    }
}

#[cfg(test)]
mod tests {
    use std::ptr;
    use std::time::{Duration, Instant};

    use super::*;
    use crate::coro::{register_offload, OffloadOutcome};
    use crate::exception;
    use crate::handle_bind::{mint_handle, HandleOwner};
    use crate::thread::axle_thread_spawn;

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
    /// The `.timeout(ms)` path: the expiry edge cancels instead of awaiting, so
    /// without this release every timed-out owned result (a DNS lookup's
    /// `AxleString`) leaks.
    ///
    /// A counting destructor makes the release observable — a leak reads `0`, a
    /// double free `2`. The last `Arc` drops on whichever side finishes second,
    /// so the count is polled to a deadline rather than read once.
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
        unsafe { axle_coro_cancel(handle) };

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
        let id = mint_handle(HandleOwner::current());
        with_tasks(|t| t.insert_done(id, 5, None, crate::coro::types::ResultDrop::None))
            .expect("a live thread always has a task table");
        assert!(matches!(try_consume(id), Consume::Value(5)));
        assert!(matches!(try_consume(id), Consume::Missing));
    }

    /// A task whose awaiter gave up on it reads as consumed at once, while it
    /// is still parked: a later `await` raises instead of waiting for an
    /// outcome nobody will be handed.
    #[test]
    fn test_try_consume_an_abandoned_task_reports_missing() {
        let id = mint_handle(HandleOwner::current());
        with_tasks(|t| t.insert_plain(id, TaskEntry::OnLoan))
            .expect("a live thread always has a task table");
        // SAFETY: `id` names a marker row, never a coroutine being resumed.
        unsafe { axle_coro_cancel(id) };
        assert!(matches!(try_consume(id), Consume::Missing));
        // SAFETY: any `i64` is acceptable input to the peek.
        assert!(unsafe { crate::coro::axle_coro_is_done(id) });
    }
}
