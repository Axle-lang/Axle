//! Blocking-IO offload — the libuv-style worker-pool side of the event loop.
//!
//! Regular files, DNS lookups and full HTTP round-trips have no readiness fd
//! `poll(2)` can subscribe to, so each operation runs on the runtime's elastic
//! worker pool and registers an awaitable handle with the runtime. An error
//! outcome is raised on the **consuming** thread when the future is awaited —
//! `try { await op } catch` behaves exactly like the sync variants.
//!
//! ## Pool
//!
//! Workers drain one queue, parked on a `Condvar` while it is empty; the pool
//! keeps a few workers for good, grows one when a job finds none idle, up to
//! its cap, and retires a grown one that stayed idle (`pool`).
//! [`register_offload`] submits a job and wakes one worker; the worker
//! publishes the job's
//! [`OffloadOutcome`] into that job's [`OffloadSlot`] and then broadcasts a
//! second, process-wide completion `Condvar` — [`wait_for_completion`] — so
//! `crate::coro_scheduler`'s idle park can block on a real wakeup instead of
//! re-polling every `crate::coro::THREAD_POLL_TICK`.
//!
//! [`submit_handoff`] is the pool's **second door** and shares all of the
//! above: same workers, same queue, same write-once slot. It differs only in
//! where the completion is announced — one carrier's inbox rather than the
//! process-wide condvar, because a handle filed in a thread-local task table
//! can only be settled by the thread that filed it. See [`crate::blocker`].
//!
//! A worker is shared across many jobs over its lifetime: it drains its
//! exception slot both before and after running a job, so a raise a job
//! leaves armed can never leak into the next job scheduled on the same
//! worker.
//!
//! ## The parts
//!
//! | Module | Holds |
//! |---|---|
//! | [`outcome`] | [`OffloadOutcome`] and the [`OffloadSlot`] a worker publishes into |
//! | [`job`] | one job and where its outcome goes: run, refused or skipped |
//! | [`pool`] | the elastic, capped worker pool and [`worker_loop`](pool), which owns no process-wide state |
//! | [`gate`] | the first-call gate in front of the one pool production uses |
//!
//! This file is the surface the rest of the runtime reaches: submit a job,
//! probe whether any is outstanding, park until one completes.
//!
//! **Submitting starts the pool; probing does not.** [`register_offload`] and
//! [`submit_handoff`] are the callers of `gate::pool`; [`has_pending`] — which
//! the idle park runs on every round — and [`wait_for_completion`] go through
//! `gate::started_pool`, which reads the slot without building (see there).

mod gate;
mod job;
mod outcome;
mod pool;

use alloc::sync::Arc;
use core::time::Duration;

pub use gate::pool_is_started;
use gate::{pool, started_pool};
pub use outcome::OffloadOutcome;
pub(crate) use outcome::OffloadSlot;

use crate::handle_bind::{mint_handle, HandleOwner};
use crate::inbox::CarrierInbox;
use crate::os_sleep;
use crate::task_table::TaskEntry;
use crate::thread::file_into_tasks;

/// Offload a blocking operation (file read, DNS lookup, HTTP round-trip) onto
/// the worker pool and return an awaitable `Future<T>` handle. The handle is a
/// `TaskEntry::Offload` filed in the same space a `spawn` uses, so `await`
/// consumes it like any other; a worker error is raised on the consuming
/// thread.
pub fn register_offload(work: impl FnOnce() -> OffloadOutcome + Send + 'static) -> i64 {
    let id = mint_handle(HandleOwner::current());
    let slot = Arc::new(OffloadSlot::new());
    pool().submit(Box::new(work), slot.clone());
    file_into_tasks(|t| t.insert_plain(id, TaskEntry::Offload(slot)));
    id
}

/// Hand a blocking foreign call to the pool on behalf of a task that has
/// parked on its result — the second submit door, used only by
/// [`crate::blocker`].
///
/// Only the announcement differs from [`register_offload`]: the worker pushes
/// `handle` onto the carrier's own inbox, so it wakes on its own kick and on
/// no other offload in the process.
pub(crate) fn submit_handoff(
    work: impl FnOnce() -> OffloadOutcome + Send + 'static,
    slot: Arc<OffloadSlot>,
    inbox: Arc<CarrierInbox>,
    handle: i64,
) {
    pool().submit_handoff(Box::new(work), slot, inbox, handle);
}

/// `true` while at least one offload job has been submitted but not yet
/// published. A worker only ever notifies [`wait_for_completion`]'s condvar
/// while this holds, so `crate::coro_scheduler`'s idle park checks it before
/// deciding whether the wait can pay off.
///
/// Peeks rather than starting the pool: one that does not exist has submitted
/// nothing.
pub fn has_pending() -> bool {
    started_pool().is_some_and(|p| p.has_pending())
}

/// Block the calling thread on the pool's completion `Condvar`, capped at
/// `timeout` — the idle park's door when [`has_pending`] holds. `timeout`
/// bounds a completion published just before the wait began, which no notify
/// reaches; the caller re-checks readiness after every park.
pub(crate) fn wait_for_completion(timeout: Duration) {
    match started_pool() {
        Some(p) => p.wait_for_completion(timeout),
        // No pool is no outstanding job, so nothing will notify. The caller
        // asked for a park of this length; serve it as a plain sleep rather
        // than return at once, which would turn its idle round into a spin.
        None => os_sleep::sleep_at_least(timeout),
    }
}

#[cfg(test)]
mod tests {
    // `std::thread` is named here for `sleep` / `yield_now` only: production
    // threads come from `crate::os_thread`, see its module docs for why.
    use std::thread;
    use std::time::Instant;

    use axle_common::lang::exception_name as exception_class_name;

    use super::pool::OFFLOAD_POOL_SIZE;
    use super::*;
    use crate::thread::with_tasks;

    fn await_slot(handle: i64) -> OffloadOutcome {
        let start = Instant::now();
        loop {
            let done = with_tasks(
                |t| matches!(t.get(&handle), Some(TaskEntry::Offload(slot)) if slot.is_finished()),
            )
            .expect("a live thread always has a task table");
            if done {
                break;
            }
            assert!(
                start.elapsed() < Duration::from_secs(5),
                "offload never completed"
            );
            thread::yield_now();
        }
        let Some(TaskEntry::Offload(slot)) = with_tasks(|t| t.remove(&handle)).flatten() else {
            panic!("handle must still be an Offload entry");
        };
        slot.take().expect("slot observed finished above")
    }

    /// A panic escaping a job must not unwind its worker out of the pool.
    /// Both halves matter: the slot is still published (so `await_slot`'s
    /// timeout is not hit — an unpublished slot never reports finished and
    /// its awaiter drives forever), and the worker survives to run the next
    /// job (nothing respawns one, so a lost worker is lost for the process).
    #[test]
    fn panicking_job_publishes_an_error_outcome_and_keeps_its_worker() {
        let h = register_offload(|| panic!("job blew up"));
        let outcome = await_slot(h);

        assert_eq!(outcome.result, 0);
        let (class, message) = outcome
            .error
            .expect("a panicking job must surface an error outcome to its awaiter");
        assert_eq!(class, exception_class_name::ILLEGAL_STATE);
        assert!(
            message.contains("panicked"),
            "unexpected message: {message}"
        );

        // The pool still has a worker for the next job.
        let next = register_offload(|| OffloadOutcome::ok(9));
        assert_eq!(await_slot(next).result, 9);
    }

    #[test]
    fn register_offload_resolves_via_pool() {
        let h = register_offload(|| OffloadOutcome::ok(7));
        let outcome = await_slot(h);
        assert_eq!(outcome.result, 7);
        assert!(outcome.error.is_none());
    }

    #[test]
    fn many_concurrent_offloads_all_resolve() {
        // More jobs than `OFFLOAD_POOL_SIZE` workers, so some queue behind
        // others — exercises the queue path, not just the immediate-pickup
        // case.
        let n = OFFLOAD_POOL_SIZE * 4;
        let handles: Vec<i64> = (0..n)
            .map(|i| register_offload(move || OffloadOutcome::ok(i as i64)))
            .collect();
        let sum: i64 = handles.into_iter().map(|h| await_slot(h).result).sum();
        let n = n as i64;
        assert_eq!(sum, n * (n - 1) / 2);
    }

    #[test]
    fn offload_error_outcome_round_trips() {
        let h = register_offload(|| OffloadOutcome::err("IOException", "boom".to_string()));
        let outcome = await_slot(h);
        let (class, message) = outcome.error.expect("err outcome must carry an error");
        assert_eq!(class, "IOException");
        assert_eq!(message, "boom");
    }

    #[test]
    fn wait_for_completion_wakes_before_timeout_on_publish() {
        let start = Instant::now();
        let h = register_offload(|| {
            thread::sleep(Duration::from_millis(20));
            OffloadOutcome::ok(1)
        });
        // A generous 5s cap: the completion notify should wake this long
        // before the cap, proving the wait doesn't degrade to a fixed sleep.
        wait_for_completion(Duration::from_secs(5));
        assert!(
            start.elapsed() < Duration::from_secs(1),
            "wait_for_completion should have woken on the publish notify, not the 5s cap"
        );
        await_slot(h);
    }
}
