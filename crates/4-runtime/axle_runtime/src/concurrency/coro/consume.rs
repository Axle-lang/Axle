//! Coroutine consumption verbs — what a wait asks of a handle, and the cancel.
//!
//! One `extern "C"` entry point, `axle_coro_cancel`. The two waits the engine
//! exports, `axle_coro_await` and `axle_coro_wait_for`, live in
//! `crate::carrier`'s `drive` because parking a task or driving the loop is the
//! carrier's choice; each asks its question of a handle through
//! [`consume_or_raise`]. The readiness peek,
//! [`axle_coro_is_done`](super::axle_coro_is_done), lives in `create.rs`.

use alloc::sync::Arc;

use crate::coro::{OffloadSlot, StashedException};
use crate::io_poller;
use crate::os_time::Monotonic;
use crate::refusal::{self, Door, Refusal};
use crate::resume_cells::CANCEL_REQUESTS;
use crate::task::tcb::current_task_handle;
use crate::task_table::TaskEntry;
use crate::thread::with_tasks;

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

/// [`Consume`] without the restash: a completed-with-exception handle hands its
/// capture back, so a caller driving several handles (`Future::all`) can restash
/// the first exception **by array order**, not by settle order.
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
    // A ready offload is drained outside the table borrow, which `slot.take()`,
    // `raise` and `capture_pending` must not run under.
    enum Step {
        Answer(ConsumeRaw),
        OffloadReady(Arc<OffloadSlot>),
    }
    let step = with_tasks(|map| match map.row(handle) {
        Some(TaskEntry::Done { .. }) => {
            // Ownership of `result` passes to the caller; `result_drop` matters
            // only on the cancel path.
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
    // No table is an absent key; `Missing` is the arm the consuming verb raises
    // on, rather than returning a fabricated value.
    .unwrap_or(Step::Answer(ConsumeRaw::Missing));
    let slot = match step {
        Step::Answer(c) => return c,
        Step::OffloadReady(slot) => slot,
    };
    let Some(outcome) = slot.take() else {
        // Published at most once and observed finished above: answered like a
        // vanished handle.
        return ConsumeRaw::Missing;
    };
    // Armed and captured on this thread, outside the table borrow.
    let (result, exception, _result_drop) = outcome.into_parts();
    match exception {
        Some(exc) => ConsumeRaw::Exception(exc),
        // `marshal::raise` arms the slot only for a registered class; an
        // unregistered one leaves it un-armed, and the raw result is surfaced
        // rather than a panic across the `extern "C"` boundary.
        None => ConsumeRaw::Value(result),
    }
}

/// Non-blocking consumption attempt. `Missing` covers an unknown, consumed or
/// abandoned handle; `WrongVerb` an OS thread's, which only `.join()` takes.
pub(crate) fn try_consume(handle: i64) -> Consume {
    match try_consume_raw(handle) {
        ConsumeRaw::Value(v) => Consume::Value(v),
        // SAFETY: the single-await path restashes at once, and this thread polls
        // `axle_has_exception` right after.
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
/// handle settled (its raise re-stashed on this thread) or was refused with an
/// `IllegalStateException` now pending, `None` while it is pending.
///
/// Every wait on a handle asks through here and differs only in what it does
/// while the answer is `None`; all serve `await`, so the door is not a parameter.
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
/// torn down, the shell plus every owned field its `frame_drops` descriptor
/// names (an `ASYNC_DROP_ARRAY` entry naming no release function leaks its
/// array). The caller must not free the frame. A join frame's collector cancels
/// the children it has not collected. A later consume raises like any
/// double-consume; a missing handle is a no-op.
///
/// A stackful task, here or on loan, owns a stack and may hold a lock, so
/// cancelling only stops waiting on it ([`crate::task_table::TaskTable::abandon`]):
/// it runs to its end and its outcome is released through the release its spawn
/// named, leaked rather than freed twice when it named none. A thread is left
/// in place.
///
/// A coroutine the round holds has its frame out with the resume loop, so the
/// request is recorded on its row and the round honours it
/// ([`crate::coro_round`]). A coroutine parked on a primitive's wait list is
/// abandoned like a task: its registration stays on the list until the release
/// that wakes it, which a teardown would make it miss.
///
/// The release `match` has no wildcard: a variant with no arm would be a leak
/// nobody wrote.
///
/// # Safety
///
/// The runtime tables are this thread's own; no pointer argument is dereferenced.
#[no_mangle]
pub unsafe extern "C" fn axle_coro_cancel(handle: i64) {
    // Removed under the borrow and torn down after it: the teardown calls libc.
    let removed = with_tasks(|table| {
        // The round owns the frame until it settles it: record the request.
        if let Some(TaskEntry::Coro(c)) = table.get_mut(&handle) {
            if c.running {
                c.cancel_requested = true;
                CANCEL_REQUESTS.with(|n| n.set(n.get().wrapping_add(1)));
                return None;
            }
        }
        match table.get(&handle) {
            // A thread cannot be cancelled.
            Some(TaskEntry::Thread(_)) => None,
            // The row stays for the outcome the task still settles; abandoning
            // it turns that outcome into a release.
            Some(TaskEntry::Stackful(_)) | Some(TaskEntry::OnLoan) => {
                table.abandon(handle);
                None
            }
            Some(TaskEntry::Coro(_)) if table.cannot_be_stopped(handle) => {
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
    // No table removes nothing: a payload this thread cannot reach is leaked
    // rather than freed twice.
    .flatten();
    // A `Done` payload has no `Drop`, so its `ResultDrop` releases it here.
    match removed {
        // SAFETY: the row was removed under the borrow above and no round held
        // it, so the frame has no other holder and nothing is resuming it.
        Some(TaskEntry::Coro(c)) => unsafe { c.frame.teardown() },
        Some(TaskEntry::Done {
            result,
            result_drop,
            exception,
            ..
        }) => {
            // SAFETY: the entry was removed under the borrow above, so this is
            // the only observer of `result`; no `await` or second `cancel`
            // can race it.
            unsafe { result_drop.release(result) };
            // No `await` will consume the capture, so it is freed here.
            if let Some(exc) = exception {
                // SAFETY: the entry is removed and never re-stashed; this is
                // the abandoned capture's sole owner.
                unsafe { exc.discard() };
            }
        }
        Some(TaskEntry::Io(io)) => {
            // Per key: a task parked on the same fd keeps its registration.
            io_poller::disarm_key(handle, io.interest().socket);
        }
        // Released by `OffloadSlot`'s `Drop`, on whichever side holds the last
        // `Arc` — often the worker; see that impl.
        Some(TaskEntry::Offload(_)) => {}
        // As above; the kick left on the inbox finds no row and is dropped.
        Some(TaskEntry::Handoff { .. }) => {}
        // Nothing removed: recorded for the round, a thread, or an abandoned task.
        None => {}
        // The entry is the timer, so removing it was the cancellation.
        Some(TaskEntry::Timer { .. }) => {}
        // Unreachable by the selection above; named so a change to it is a
        // site the compiler sends here.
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
        let h = unsafe { axle_thread_spawn(worker, ptr::null_mut(), None) };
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
