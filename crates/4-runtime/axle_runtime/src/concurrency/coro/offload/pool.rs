//! The worker pool and the loop each of its threads runs.
//!
//! The pool keeps [`OFFLOAD_POOL_SIZE`] workers for good and grows past them on
//! demand: a job queued while no worker is idle starts one more, up to
//! [`OFFLOAD_POOL_MAX`], and a worker beyond the core count that stays idle for
//! [`IDLE_RETIRE`] leaves. A fixed pool is the wrong shape for what it runs —
//! blocking calls of unbounded length, an `accept` with no client, a read from
//! a peer that says nothing — because enough of them hold every worker, and the
//! next call, however short, queues behind calls that may never return.
//!
//! Entry: [`Pool::start`] hands back an independently owned instance and its
//! core workers' join handles — it names no process-wide state, which is what
//! lets a test drive queuing, growth and shutdown without touching the
//! singleton [`super::gate`] keeps. Exit: every submitted job publishes an
//! outcome into its slot exactly once, panicking or not, and the worker that
//! ran it survives to take the next one.

use core::time::Duration;
use std::collections::VecDeque;
use std::panic::{self, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;

use axle_common::lang::exception_name as exception_class_name;

use super::outcome::{OffloadOutcome, OffloadSlot};
use crate::coro_scheduler;
use crate::inbox::CarrierInbox;
use crate::os_thread::{self, JoinHandle};
use crate::stackfmt::StackStr;
use crate::sync::{Condvar, Mutex};
use crate::{diag, spawn_latch, thread_names, thread_teardown};

/// Workers the pool keeps for good — libuv's `UV_THREADPOOL_SIZE` default.
/// Local to this pool, not a threshold sema and codegen share.
pub(super) const OFFLOAD_POOL_SIZE: usize = 4;

/// The most workers the pool grows to. A design bound on the threads a program
/// can pin in blocking calls at once: past it, a call queues behind the ones
/// in flight rather than asking the platform for another thread.
pub(super) const OFFLOAD_POOL_MAX: usize = 256;

/// How long a worker beyond the core count stays idle before it leaves.
pub(super) const IDLE_RETIRE: Duration = Duration::from_secs(10);

/// Room for a worker's name: the fixed prefix and a pool index. Built on the
/// stack rather than with `format!`, whose symbol the linker follows into
/// `alloc` and `std` in every program (`crate::stackfmt`).
const WORKER_NAME_BYTES: usize = 32;

pub(super) type Job = Box<dyn FnOnce() -> OffloadOutcome + Send + 'static>;

/// Where a completed job's outcome lands, and who is told about it.
///
/// The pool's two clients differ in exactly this: a coroutine client's result
/// is re-checked by whoever parked on the process-wide completion condvar,
/// where a handoff's wakes one carrier's own inbox by handle.
enum Completion {
    /// [`crate::coro::register_offload`]'s client: publish, then broadcast the
    /// process-wide completion condvar.
    Broadcast(Arc<OffloadSlot>),
    /// [`crate::blocker::handoff::submit`]'s client: publish, then push `handle` onto
    /// the submitting carrier's inbox and notify it.
    Kick {
        slot: Arc<OffloadSlot>,
        inbox: Arc<CarrierInbox>,
        handle: i64,
    },
}

impl Completion {
    /// Whether this completion is announced on [`Pool::completed`].
    ///
    /// A kick wakes one inbox instead, so counting it in `in_flight` would
    /// leave [`Pool::has_pending`] true with nobody to notify — the condvar it
    /// names is not the one that fires.
    fn broadcasts(&self) -> bool {
        matches!(self, Completion::Broadcast(_))
    }

    /// Publish the outcome, then announce it. In that order, so whoever wakes
    /// on the announcement already has a result to read.
    fn finish(self, outcome: OffloadOutcome) {
        match self {
            Completion::Broadcast(slot) => slot.publish(outcome),
            Completion::Kick {
                slot,
                inbox,
                handle,
            } => {
                slot.publish(outcome);
                inbox.kick(handle);
            }
        }
    }
}

/// A queued job paired with where its result goes.
struct JobEnvelope {
    job: Job,
    completion: Completion,
}

/// The jobs waiting for a worker, and the counts growth decides on — under one
/// lock, so the question "is anyone free to take this job?" is answered by the
/// same state the workers change as they take one.
struct Queue {
    jobs: VecDeque<JobEnvelope>,
    /// Workers alive, the core and the extra ones both.
    workers: usize,
    /// Workers waiting for a job right now.
    idle: usize,
}

/// A pool of worker threads draining a shared job queue — see the module
/// header for its shape. Owns no global state itself: [`pool()`] lazily starts
/// the one instance production code uses, and a test may [`Pool::start`] its
/// own to exercise queuing, growth or shutdown in isolation.
pub(super) struct Pool {
    queue: Mutex<Queue>,
    has_work: Condvar,
    completed_lock: Mutex<()>,
    completed: Condvar,
    shutdown: AtomicBool,
    /// **Broadcast** jobs submitted but not yet published. A heuristic for the
    /// idle park, so `Relaxed`. A handoff is not counted: it never notifies
    /// `completed`, and [`Pool::has_pending`] would read true with nobody to
    /// satisfy it.
    in_flight: AtomicUsize,
}

impl Pool {
    /// Start `size` persistent workers draining a fresh, empty queue.
    /// Returns the pool handle plus its workers' join handles — the caller
    /// decides whether to ever join them: production never does, and a test
    /// that stops its own pool joins them after asking it to stop.
    pub(super) fn start(size: usize) -> (Arc<Self>, Vec<JoinHandle<()>>) {
        let pool = Arc::new(Pool {
            queue: Mutex::new(Queue {
                jobs: VecDeque::new(),
                workers: 0,
                idle: 0,
            }),
            has_work: Condvar::new(),
            completed_lock: Mutex::new(()),
            completed: Condvar::new(),
            shutdown: AtomicBool::new(false),
            in_flight: AtomicUsize::new(0),
        });
        // Latched before any worker runs; never withdrawn, since an empty pool
        // aborts below.
        let _ = spawn_latch::mark_threads_spawned();
        let handles: Vec<JoinHandle<()>> = (0..size)
            .filter_map(|i| {
                // Counted before the thread exists, so a job queued in the
                // meantime does not read an empty pool and start one more.
                pool.queue.lock().workers += 1;
                // A refused worker shrinks the pool; the queue drains all the
                // same.
                let started = spawn_worker(&pool, i);
                if started.is_none() {
                    pool.queue.lock().workers -= 1;
                }
                started
            })
            .collect();
        if handles.is_empty() {
            // No worker drains the queue, and the `await` that reaches here
            // has no handle to refuse.
            diag::abort_with_diag(format_args!(
                "the operating system refused to create any offload pool worker"
            ));
        }
        (pool, handles)
    }

    /// Queue `job`/`slot` and wake one worker.
    pub(super) fn submit(self: &Arc<Self>, job: Job, slot: Arc<OffloadSlot>) {
        self.enqueue(job, Completion::Broadcast(slot));
    }

    /// Queue a handoff: `job`'s outcome is published into `slot`, and `handle`
    /// is then kicked onto `inbox` — the submitting carrier's own, which is the
    /// only place a completion of this job can be delivered.
    pub(super) fn submit_handoff(
        self: &Arc<Self>,
        job: Job,
        slot: Arc<OffloadSlot>,
        inbox: Arc<CarrierInbox>,
        handle: i64,
    ) {
        self.enqueue(
            job,
            Completion::Kick {
                slot,
                inbox,
                handle,
            },
        );
    }

    /// Queue a job, wake one worker, and start one more when none was idle to
    /// take it.
    ///
    /// Decided under the queue lock the workers' idle count lives under, and
    /// the worker count raised before the thread exists: two submissions can
    /// neither claim one idle worker nor both grow for one job.
    fn enqueue(self: &Arc<Self>, job: Job, completion: Completion) {
        // A kick never notifies `completed`, so it is not counted.
        if completion.broadcasts() {
            self.in_flight.fetch_add(1, Ordering::Relaxed);
        }
        let grow = {
            let mut q = self.queue.lock();
            q.jobs.push_back(JobEnvelope { job, completion });
            let grow = q.idle < q.jobs.len() && q.workers < OFFLOAD_POOL_MAX;
            if grow {
                q.workers += 1;
            }
            grow
        };
        self.has_work.notify_one();
        if grow && spawn_worker(self, usize::MAX).is_none() {
            // Refused: the job waits for a worker that exists, which is the
            // fixed pool's behaviour and never a lost job.
            self.queue.lock().workers -= 1;
        }
    }

    /// Workers alive right now — what the growth tests observe.
    #[cfg(test)]
    pub(super) fn worker_count(&self) -> usize {
        self.queue.lock().workers
    }

    /// `true` while at least one **broadcast** job hasn't published yet — a
    /// handoff has an inbox to wake instead (see `in_flight`).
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
    /// Does not join — the test decides when to wait on the handles
    /// [`Pool::start`] returned.
    ///
    /// A test's door: the process-wide pool is never torn down — its workers
    /// idle-block on `has_work` and are reaped by the OS at process exit.
    #[cfg(test)]
    pub(super) fn request_shutdown(&self) {
        self.shutdown.store(true, Ordering::Release);
        let guard = self.queue.lock();
        self.has_work.notify_all();
        drop(guard);
    }
}

/// Whether a worker parked on an empty queue should keep waiting: only while
/// the queue is empty AND shutdown hasn't been requested. A queued job is
/// always drained before a worker exits, even mid-shutdown. Pure, so every
/// branch is tested without a real pool.
fn should_keep_waiting(queue_is_empty: bool, shutdown_requested: bool) -> bool {
    queue_is_empty && !shutdown_requested
}

/// Start one worker on `pool`, named by `index` — `usize::MAX` for one the
/// pool grew, which has no fixed place in it.
fn spawn_worker(pool: &Arc<Pool>, index: usize) -> Option<JoinHandle<()>> {
    let p = Arc::clone(pool);
    let mut name = StackStr::<WORKER_NAME_BYTES>::new();
    // Infallible: `StackStr` truncates instead of failing, and a clipped worker
    // name is a diagnostic detail, not a fault.
    let _ = if index == usize::MAX {
        thread_names::write_offload_extra_worker(&mut name)
    } else {
        thread_names::write_offload_worker(&mut name, index)
    };
    os_thread::spawn(name.as_str(), move || worker_loop(p))
}

/// What a worker waiting on an empty queue does next.
enum Idle {
    /// A job is there: run it.
    Run(JobEnvelope),
    /// Leave the pool: shutdown was asked for, or this worker is one the pool
    /// grew and has been idle for [`IDLE_RETIRE`].
    Leave,
}

/// Wait for the next job, or for the reason to leave.
fn next_job(pool: &Pool) -> Idle {
    let mut q = pool.queue.lock();
    loop {
        if let Some(envelope) = q.jobs.pop_front() {
            return Idle::Run(envelope);
        }
        let shutdown = pool.shutdown.load(Ordering::Acquire);
        if !should_keep_waiting(true, shutdown) {
            q.workers -= 1;
            return Idle::Leave;
        }
        q.idle += 1;
        let since = crate::os_time::Monotonic::now();
        pool.has_work.wait_for(&mut q, IDLE_RETIRE);
        q.idle -= 1;
        let idled = crate::os_time::Monotonic::now().saturating_duration_since(since);
        if q.jobs.is_empty() && idled >= IDLE_RETIRE && q.workers > OFFLOAD_POOL_SIZE {
            q.workers -= 1;
            return Idle::Leave;
        }
    }
}

/// One worker's lifetime: block for a job, run it, publish the outcome,
/// repeat. The exception slot is drained on both sides of each job, so no job
/// starts under another's raise.
///
/// A panic escaping a job is caught and funnelled into an error outcome:
/// unwinding would lose the worker for good and leave the slot unpublished,
/// its awaiter waiting forever. The outcome is published before the notify,
/// so a woken waiter always finds it; a missed notify costs at most the park's
/// `MAX_PARK` cap.
///
/// On the way out a worker runs [`thread_teardown::run`], the stand-in for the
/// destructors its thread-local recyclers deliberately lack.
fn worker_loop(pool: Arc<Pool>) {
    loop {
        let JobEnvelope { job, completion } = match next_job(&pool) {
            Idle::Run(envelope) => envelope,
            Idle::Leave => {
                thread_teardown::run();
                return;
            }
        };
        discard_stray_raise();
        let outcome = match panic::catch_unwind(AssertUnwindSafe(job)) {
            Ok(outcome) => outcome,
            Err(_) => OffloadOutcome::err(
                exception_class_name::ILLEGAL_STATE,
                "async offload worker panicked".to_string(),
            ),
        };
        discard_stray_raise();
        let broadcasts = completion.broadcasts();
        completion.finish(outcome);
        if broadcasts {
            // Falls with the notify, never before: `has_pending` reads true
            // until the wake it promises has been sent.
            pool.in_flight.fetch_sub(1, Ordering::Relaxed);
            let _guard = pool.completed_lock.lock();
            pool.completed.notify_all();
        }
    }
}

/// Take whatever raise this worker's slot holds and free it: no awaiter will
/// ever be shown it, and dropping the capture unfreed would leak a user
/// exception object.
fn discard_stray_raise() {
    if let Some(stray) = coro_scheduler::capture_pending() {
        // SAFETY: just taken off this worker's own slot, so it is neither
        // re-stashed nor delivered to a catch — it is abandoned.
        unsafe { stray.discard() };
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

    /// Jobs that wait on each other all run: a pool of one grows a worker per
    /// job no idle worker could take, so three jobs that each wait for the
    /// other two to have started finish instead of queueing forever behind the
    /// first.
    #[test]
    fn test_pool_grows_past_its_core_when_every_worker_is_busy() {
        use core::sync::atomic::AtomicUsize;
        use std::time::Instant;

        static STARTED: AtomicUsize = AtomicUsize::new(0);
        const JOBS: usize = 3;

        let (pool, _handles) = Pool::start(1);
        let slots: Vec<Arc<OffloadSlot>> =
            (0..JOBS).map(|_| Arc::new(OffloadSlot::new())).collect();
        for slot in &slots {
            pool.submit(
                Box::new(|| {
                    STARTED.fetch_add(1, Ordering::SeqCst);
                    let start = Instant::now();
                    while STARTED.load(Ordering::SeqCst) < JOBS {
                        if start.elapsed() > Duration::from_secs(10) {
                            return OffloadOutcome::ok(0);
                        }
                        thread::sleep(Duration::from_millis(1));
                    }
                    OffloadOutcome::ok(1)
                }),
                slot.clone(),
            );
        }
        let start = Instant::now();
        while slots.iter().any(|s| !s.is_finished()) {
            assert!(
                start.elapsed() < Duration::from_secs(20),
                "the jobs never all finished"
            );
            thread::sleep(Duration::from_millis(5));
        }
        for slot in &slots {
            assert_eq!(
                slot.take().map(|o| o.result),
                Some(1),
                "a job ran without the others running beside it"
            );
        }
        assert!(
            pool.worker_count() >= JOBS,
            "the pool did not grow to the demand"
        );
        pool.request_shutdown();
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
