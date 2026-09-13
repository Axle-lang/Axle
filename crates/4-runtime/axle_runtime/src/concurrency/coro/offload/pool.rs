//! The bounded worker pool and the loop each of its threads runs.
//!
//! Entry: [`Pool::start`] hands back an independently owned instance and its
//! workers' join handles — it names no process-wide state, which is what lets a
//! test drive queuing and shutdown without touching the singleton [`super::gate`]
//! keeps. Exit: every submitted job publishes an outcome into its slot exactly
//! once, panicking or not, and the worker that ran it survives to take the
//! next one.

use core::fmt::Write as _;
use core::time::Duration;
use std::collections::VecDeque;
use std::panic::{self, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;

use axle_common::lang::exception_name as exception_class_name;

use super::outcome::{OffloadOutcome, OffloadSlot};
use crate::coro_scheduler;
use crate::os_thread::{self, JoinHandle};
use crate::stackfmt::StackStr;
use crate::sync::{Condvar, Mutex};
use crate::{diag, thread, thread_teardown};

/// Persistent worker-thread count for the blocking-offload pool. Matches
/// libuv's `UV_THREADPOOL_SIZE` default: enough concurrent blocking ops
/// (file/DNS/HTTP) in flight to keep the event loop's own thread free,
/// without paying for an OS thread per call. Internal to this pool, not a
/// routing threshold shared between sema and codegen, so it stays a local
/// `const` rather than an `axle_common::limits` entry (CONV-007 governs the
/// cross-phase case only).
pub(super) const OFFLOAD_POOL_SIZE: usize = 4;

/// Room for a worker's name: the fixed prefix and a pool index. Built on the
/// stack rather than with `format!`, whose symbol the linker follows into
/// `alloc` and `std` in every program (`crate::stackfmt`).
const WORKER_NAME_BYTES: usize = 32;

pub(super) type Job = Box<dyn FnOnce() -> OffloadOutcome + Send + 'static>;

/// A queued job paired with the slot its result lands in.
struct JobEnvelope {
    job: Job,
    slot: Arc<OffloadSlot>,
}

/// A bounded pool of persistent worker threads draining a shared job queue.
/// Owns no global state itself — [`pool()`] lazily starts the one instance
/// production code uses, and a test may [`Pool::start`] its own to exercise
/// queuing or shutdown in isolation.
pub(super) struct Pool {
    queue: Mutex<VecDeque<JobEnvelope>>,
    has_work: Condvar,
    completed_lock: Mutex<()>,
    completed: Condvar,
    shutdown: AtomicBool,
    /// Jobs submitted but not yet published — queued or currently running.
    /// Incremented by [`Pool::submit`], decremented by [`worker_loop`] right
    /// after it publishes. A heuristic only (nothing depends on its exact
    /// value for correctness, unlike [`OffloadSlot`]'s own lock), so
    /// `Relaxed` traffic is enough.
    in_flight: AtomicUsize,
}

impl Pool {
    /// Start `size` persistent workers draining a fresh, empty queue.
    /// Returns the pool handle plus its workers' join handles — the caller
    /// decides whether to ever join them (see [`Pool::request_shutdown`]).
    pub(super) fn start(size: usize) -> (Arc<Self>, Vec<JoinHandle<()>>) {
        let pool = Arc::new(Pool {
            queue: Mutex::new(VecDeque::new()),
            has_work: Condvar::new(),
            completed_lock: Mutex::new(()),
            completed: Condvar::new(),
            shutdown: AtomicBool::new(false),
            in_flight: AtomicUsize::new(0),
        });
        // The workers below are real OS threads. Latch the multi-threading
        // flag BEFORE any of them can run, so the single-threaded fast paths
        // (`handles::with_mut`, the thread-local `frame_pool`) take the
        // synchronised path from the first offloaded operation onwards. A
        // refused worker aborts below, so the announcement is never
        // withdrawn here and what the latch held is not kept.
        let _ = thread::mark_threads_spawned();
        let handles: Vec<JoinHandle<()>> = (0..size)
            .filter_map(|i| {
                let p = pool.clone();
                let mut name = StackStr::<WORKER_NAME_BYTES>::new();
                // Infallible: `StackStr` truncates instead of failing, and a
                // clipped worker name is a diagnostic detail, not a fault.
                let _ = write!(name, "axle-offload-{i}");
                // A worker the platform refuses shrinks the pool, and a
                // smaller pool drains the same queue correctly, only with
                // less concurrency — the constant is a ceiling on threads,
                // not a promise the queue depends on.
                os_thread::spawn(name.as_str(), move || worker_loop(p))
            })
            .collect();
        if handles.is_empty() {
            // No worker at all is a queue nothing will ever drain: every
            // offloaded operation would park its awaiter forever, which is
            // worse than saying so. The thread-limit case a program can
            // recover from is `spawn`'s, which raises; this one is reached
            // by an `await` on a file or a lookup, with no handle to refuse.
            diag::abort_with_diag(format_args!(
                "Axle runtime: the operating system refused to create any offload pool worker"
            ));
        }
        (pool, handles)
    }

    /// Queue `job`/`slot` and wake one worker.
    pub(super) fn submit(&self, job: Job, slot: Arc<OffloadSlot>) {
        self.in_flight.fetch_add(1, Ordering::Relaxed);
        {
            let mut q = self.queue.lock();
            q.push_back(JobEnvelope { job, slot });
        }
        self.has_work.notify_one();
    }

    /// `true` while at least one submitted job hasn't published yet.
    pub(super) fn has_pending(&self) -> bool {
        self.in_flight.load(Ordering::Relaxed) > 0
    }

    /// Block on the completion `Condvar`, capped at `timeout`. See the
    /// module-level [`wait_for_completion`] free function for the full
    /// contract.
    pub(super) fn wait_for_completion(&self, timeout: Duration) {
        let mut guard = self.completed_lock.lock();
        self.completed.wait_for(&mut guard, timeout);
    }

    /// Tell every worker to exit once its queue empties, and wake any
    /// currently parked on the empty-queue wait so none is left blocked.
    /// Does not join — the caller (a test; see the module doc) decides when
    /// to wait on the handles [`Pool::start`] returned.
    ///
    /// Only the isolated-pool tests drive this: the process-wide `pool()`
    /// singleton is never torn down — its workers idle-block on `has_work`
    /// and are reaped by the OS at process exit — so the graceful-shutdown
    /// path exists for deterministic test teardown, not production.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(super) fn request_shutdown(&self) {
        self.shutdown.store(true, Ordering::Release);
        let guard = self.queue.lock();
        self.has_work.notify_all();
        drop(guard);
    }
}

/// Whether a worker parked on an empty queue should keep waiting: only while
/// the queue is empty AND shutdown hasn't been requested. A queued job is
/// always drained before a worker exits, even mid-shutdown. Pulled out as a
/// pure predicate — tested directly below — for the same reason
/// `coro_scheduler::is_known_not_ready` is: driving a real worker pool
/// through every branch would be slower and, for the shared global pool,
/// unsafe to interleave with sibling tests.
fn should_keep_waiting(queue_is_empty: bool, shutdown_requested: bool) -> bool {
    queue_is_empty && !shutdown_requested
}

/// One worker's lifetime: block for a job, run it, publish the outcome,
/// repeat. Reused across many jobs — see the module doc for why the
/// exception slot is drained on both sides of the call.
///
/// A worker is a thread the runtime created, so it owes what every such
/// thread owes on the way out: the per-thread caches its jobs filled. The
/// jobs here are stdlib natives — a DNS lookup, an HTTP exchange, a file
/// read — and they allocate through the string and block recyclers exactly
/// as any other Axle code does. [`thread_teardown::run`] is the explicit
/// stand-in for the destructors these thread-locals deliberately do not have,
/// and without the call a worker's share of them is simply lost.
fn worker_loop(pool: Arc<Pool>) {
    loop {
        let envelope = {
            let mut q = pool.queue.lock();
            while should_keep_waiting(q.is_empty(), pool.shutdown.load(Ordering::Acquire)) {
                pool.has_work.wait(&mut q);
            }
            match q.pop_front() {
                Some(e) => e,
                // Empty queue and told to stop: exit instead of parking on
                // `has_work` again — the shutdown path's correctness
                // property (see `should_keep_waiting`'s tests).
                None => {
                    thread_teardown::run();
                    return;
                }
            }
        };
        // Drain a stray raise left by a PREVIOUS job on this worker before
        // starting a new one — belt-and-braces alongside the post-job drain
        // below, so no job ever starts under another job's exception state.
        let _ = coro_scheduler::capture_pending();
        // A job closure resolves its own errors into `OffloadOutcome::err`, so
        // a panic escaping one is already a bug — but letting it unwind out of
        // `worker_loop` turns that bug into two unrecoverable ones: this worker
        // leaves the pool for good (nothing respawns it, so enough panics
        // starve the pool to zero and every later offload waits forever), and
        // this job's slot is never published, so `is_finished()` stays false
        // and its awaiter drives the loop forever instead of failing. Funnel
        // the panic into the ordinary error outcome the consume path already
        // raises from: the worker survives and the awaiter gets a diagnosable
        // exception, exactly as it did when each offload owned a joinable
        // thread and `join()` surfaced the panic as `Err`.
        let outcome = match panic::catch_unwind(AssertUnwindSafe(|| (envelope.job)())) {
            Ok(outcome) => outcome,
            Err(_) => OffloadOutcome::err(
                exception_class_name::ILLEGAL_STATE,
                "async offload worker panicked".to_string(),
            ),
        };
        // A well-formed `work` closure always resolves its own errors into
        // `OffloadOutcome::err` (every call site under `net/` does), so this
        // capture is a defensive reset, not the primary error channel: it
        // exists solely so a worker reused for the next job never starts it
        // with this job's exception slot still armed.
        let _ = coro_scheduler::capture_pending();
        envelope.slot.publish(outcome);
        pool.in_flight.fetch_sub(1, Ordering::Relaxed);
        // Publish-then-notify: the outcome is behind `slot.result`'s own
        // lock (visible to whoever later takes it, independent of this
        // notify) before this wakes a park blocked on `completed` — a
        // waiter that wakes here always has a real completion to find on
        // its next re-check. Even a notify a waiter narrowly misses (it
        // hadn't started waiting yet) only costs bounded latency: the park
        // side caps the wait at `coro_scheduler::MAX_PARK` and its caller
        // always re-checks readiness after every park regardless of why it
        // woke, so this can never strand an awaiter.
        let _guard = pool.completed_lock.lock();
        pool.completed.notify_all();
    }
}

#[cfg(test)]
mod tests {
    // `sleep` only. A thread is created through `crate::os_thread`, never
    // `std::thread::spawn` — see that module for why naming it anywhere in
    // this crate is not free.
    use std::sync::Arc;
    use std::thread;

    use super::*;

    #[test]
    fn should_keep_waiting_exits_on_shutdown_even_with_an_empty_queue() {
        assert!(should_keep_waiting(true, false));
        assert!(!should_keep_waiting(true, true));
        assert!(!should_keep_waiting(false, false));
        // A job queued during shutdown is still drained before exit — the
        // worker's `pop_front` runs unconditionally once the wait breaks.
        assert!(!should_keep_waiting(false, true));
    }

    #[test]
    fn shutdown_unblocks_a_worker_parked_on_an_empty_queue() {
        // An isolated pool, independent of the process-wide singleton
        // `pool()` uses — safe to shut down without disturbing any other
        // test that calls `register_offload` concurrently.
        let (pool, handles) = Pool::start(2);
        // Give both workers time to reach the empty-queue wait before
        // requesting shutdown, so this exercises the "already parked" case
        // rather than the race the predicate test above already covers.
        thread::sleep(Duration::from_millis(20));
        pool.request_shutdown();
        for h in handles {
            h.join().expect(
                "a worker must exit cleanly once shutdown is requested, not stay blocked on the empty queue",
            );
        }
    }

    #[test]
    fn shutdown_still_drains_a_job_queued_before_it() {
        let (pool, handles) = Pool::start(1);
        let slot = Arc::new(OffloadSlot::new());
        pool.submit(Box::new(|| OffloadOutcome::ok(99)), slot.clone());
        pool.request_shutdown();
        for h in handles {
            h.join()
                .expect("worker must drain the queued job before exiting");
        }
        assert_eq!(
            slot.take().map(|o| o.result),
            Some(99),
            "a job queued before shutdown must still be run, not dropped"
        );
    }
}
