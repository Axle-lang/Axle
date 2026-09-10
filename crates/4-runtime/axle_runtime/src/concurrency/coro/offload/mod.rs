//! Blocking-IO offload — the libuv-style worker-pool side of the event loop.
//!
//! Regular files, DNS lookups and full HTTP round-trips have no readiness fd
//! `poll(2)` can subscribe to, so each operation runs on a bounded pool of
//! persistent worker threads and registers an awaitable handle with the
//! runtime. An error outcome is raised on the **consuming** thread when the
//! future is awaited — `try { await op } catch` behaves exactly like the
//! sync variants.
//!
//! ## Pool
//!
//! [`OFFLOAD_POOL_SIZE`] persistent workers drain a `Mutex<VecDeque<Job>>`,
//! parked on a `Condvar` while the queue is empty. [`register_offload`]
//! submits a job and wakes one worker; [`worker_loop`] publishes the job's
//! [`OffloadOutcome`] into that job's [`OffloadSlot`] and then broadcasts a
//! second, process-wide completion `Condvar` — [`wait_for_completion`] — so
//! `crate::coro_scheduler`'s idle park can block on a real wakeup instead of
//! re-polling every `crate::coro::THREAD_POLL_TICK`.
//!
//! A worker is shared across many jobs over its lifetime, unlike the
//! thread-per-op model this replaces: [`worker_loop`] drains this thread's
//! exception slot both before and after running a job, so a raise a job
//! leaves armed can never leak into the next job scheduled on the same
//! worker.
//!
//! ## The three parts
//!
//! | Module | Holds |
//! |---|---|
//! | [`outcome`] | [`OffloadOutcome`] and the [`OffloadSlot`] a worker publishes into |
//! | [`pool`] | the bounded worker pool and [`worker_loop`](pool), which owns no process-wide state |
//! | [`gate`] | the first-call gate in front of the one pool production uses |
//!
//! This file is the surface the rest of the runtime reaches: submit a job,
//! probe whether any is outstanding, park until one completes.
//!
//! **Submitting starts the pool; probing does not.** [`register_offload`] is
//! the only caller of `gate::pool`; [`has_pending`] — which the idle park runs
//! on every round — and [`wait_for_completion`] go through `gate::started_pool`,
//! which reads the slot without building. A probe that started the pool would
//! give an async program with no offload in it four OS threads and would latch
//! the process's multi-threaded flag, taking every collection handle off its
//! single-threaded path, with nothing in the program's behaviour to say so.

mod gate;
mod outcome;
mod pool;

use core::time::Duration;
use std::sync::Arc;

use crate::os_time;

pub use gate::pool_is_started;
use gate::{pool, started_pool};
pub use outcome::OffloadOutcome;
pub(crate) use outcome::OffloadSlot;

use crate::task_table::TaskEntry;
use crate::thread::{file_into_tasks, next_handle};

/// Offload a blocking operation (file read, DNS lookup, HTTP round-trip) onto
/// the worker pool and return an awaitable `Future<T>` handle. Unlike a user
/// `spawn` `Task<T>`, the result is consumed with `await`, and a worker error
/// is raised on the consuming thread.
pub fn register_offload(work: impl FnOnce() -> OffloadOutcome + Send + 'static) -> i64 {
    let id = next_handle();
    let slot = Arc::new(OffloadSlot::new());
    pool().submit(Box::new(work), slot.clone());
    file_into_tasks(|t| t.insert_plain(id, TaskEntry::Offload(slot)));
    id
}

/// `true` while at least one offload job has been submitted but not yet
/// published. A worker only ever notifies [`wait_for_completion`]'s condvar
/// while this holds, so `crate::coro_scheduler`'s idle park checks it before
/// deciding whether the wait can pay off.
///
/// Peeks rather than starting the pool (see [`started`]): a pool that does not
/// exist has submitted nothing, so `false` is the true answer and not a
/// fallback.
pub fn has_pending() -> bool {
    started_pool().is_some_and(|p| p.has_pending())
}

/// Block the calling thread on the pool's completion `Condvar`, capped at
/// `timeout`. Called only from `crate::coro_scheduler`'s idle park, and only
/// when [`has_pending`] observed at least one outstanding job: a worker
/// publishing its result always notifies this condvar afterward (see
/// [`worker_loop`]), so a genuine completion wakes the park well before
/// `timeout` in the common case. `timeout` is the bound that keeps a
/// completion racing narrowly ahead of this call (published just before
/// anyone started waiting) a bounded-latency event, never a hang — the
/// caller's own loop always re-checks readiness after every park regardless
/// of why it woke.
pub(crate) fn wait_for_completion(timeout: Duration) {
    match started_pool() {
        Some(p) => p.wait_for_completion(timeout),
        // No pool is no outstanding job, so nothing will notify. The caller
        // asked for a park of this length; serve it as a plain sleep rather
        // than return at once, which would turn its idle round into a spin.
        None => os_time::sleep_at_least(timeout),
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::*;
    // `sleep` / `yield_now` only. A thread is created through
    // `crate::os_thread`, never `std::thread::spawn` — see that module
    // for why naming it anywhere in this crate is not free.
    use axle_common::lang::exception_name as exception_class_name;

    use super::pool::OFFLOAD_POOL_SIZE;
    use crate::thread::with_tasks;
    use std::thread;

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
