//! The worker pool and the loop each of its threads runs.
//!
//! The pool keeps [`OFFLOAD_POOL_SIZE`] workers for good and grows past them on
//! demand: a job queued while no worker is idle starts one more, up to
//! [`OFFLOAD_POOL_MAX`], and a worker beyond the core count idle for
//! [`IDLE_RETIRE`] leaves. A fixed pool is the wrong shape for blocking calls of
//! unbounded length (an `accept` with no client): enough of them hold every
//! worker, and the next call queues behind calls that may never return.
//!
//! Entry: [`Pool::start`] returns an independently owned instance and its core
//! workers' join handles; it names no process-wide state, so a test drives
//! queuing, growth and shutdown apart from the singleton [`super::gate`] keeps.
//! Exit: every submitted job publishes an outcome into its slot exactly once, run,
//! panicked, refused by a full queue or skipped because nobody waits for it, and a
//! worker survives its job to take the next.

use alloc::collections::VecDeque;
use alloc::sync::Arc;
use core::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use core::time::Duration;

use super::job::{Completion, Job, JobEnvelope};
use super::outcome::{OffloadOutcome, OffloadSlot};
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

/// The most jobs that wait for a worker. Submissions a peer can provoke would grow the
/// queue without end behind blocked workers: past this one the call is refused, and its
/// caller reads an `IOException`.
pub(super) const OFFLOAD_QUEUE_MAX: usize = 128 * 1024;

/// How many workers a pool keeps and grows to, and how many jobs may wait for them.
#[derive(Debug, Clone, Copy)]
pub(super) struct PoolLimits {
    pub(super) kept_workers: usize,
    pub(super) most_workers: usize,
    pub(super) queued_jobs: usize,
}

impl PoolLimits {
    pub(super) const PROCESS_WIDE: Self = Self {
        kept_workers: OFFLOAD_POOL_SIZE,
        most_workers: OFFLOAD_POOL_MAX,
        queued_jobs: OFFLOAD_QUEUE_MAX,
    };
}

/// How long a worker beyond the core count stays idle before it leaves.
pub(super) const IDLE_RETIRE: Duration = Duration::from_secs(10);

/// Room for a worker's name: the prefix and a pool index. Built on the stack
/// because `format!` drags `alloc` and `std` into every program
/// (`crate::stackfmt`).
const WORKER_NAME_BYTES: usize = 32;

/// What the queue did with a job.
#[must_use = "a refused job still owes its submitter an outcome"]
enum Admission {
    /// Queued: a worker that exists takes it.
    Queued,
    /// Queued with no idle worker left for it. The new worker is counted already.
    QueuedForNewWorker,
    /// The queue is full. The job comes back, unrun.
    Refused(JobEnvelope),
}

/// The jobs waiting for a worker and the counts growth decides on, under one
/// lock so "is anyone free to take this job?" reads the state workers change.
struct Queue {
    jobs: VecDeque<JobEnvelope>,
    /// Workers alive, the core and the extra ones both.
    workers: usize,
    /// Workers waiting for a job right now.
    idle: usize,
}

impl Queue {
    /// Queue a job, or hand it back when `limits` leaves no room.
    ///
    /// The worker count is raised here, under the lock and before the thread exists: two
    /// submissions can neither claim one idle worker nor both grow for one job.
    fn admit(&mut self, envelope: JobEnvelope, limits: PoolLimits) -> Admission {
        if self.jobs.len() >= limits.queued_jobs {
            return Admission::Refused(envelope);
        }
        self.jobs.push_back(envelope);
        let grows = self.idle < self.jobs.len() && self.workers < limits.most_workers;
        match grows {
            true => {
                self.workers += 1;
                Admission::QueuedForNewWorker
            }
            false => Admission::Queued,
        }
    }
}

/// A pool of worker threads draining a shared job queue. [`pool()`] lazily
/// starts the one instance production uses; a test may [`Pool::start`] its own.
pub(super) struct Pool {
    limits: PoolLimits,
    queue: Mutex<Queue>,
    has_work: Condvar,
    completed_lock: Mutex<()>,
    completed: Condvar,
    shutdown: AtomicBool,
    /// **Broadcast** jobs submitted but not yet published; a heuristic for the
    /// idle park, so `Relaxed`. A handoff is not counted (see
    /// [`Completion::broadcasts`]).
    in_flight: AtomicUsize,
}

impl Pool {
    /// Start the kept workers of `limits` draining a fresh queue. The caller owns
    /// the join handles: production never joins, a test joins after shutdown.
    pub(super) fn start(limits: PoolLimits) -> (Arc<Self>, Vec<JoinHandle<()>>) {
        let pool = Arc::new(Pool {
            limits,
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
        let handles: Vec<JoinHandle<()>> = (0..limits.kept_workers)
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

    /// Queue a job and wake a worker for it, or answer it with a refusal when the queue is
    /// full. Either way its slot is published once, so no caller learns a second path.
    fn enqueue(self: &Arc<Self>, job: Job, completion: Completion) {
        // A kick never notifies `completed`, so it is not counted.
        if completion.broadcasts() {
            self.in_flight.fetch_add(1, Ordering::Relaxed);
        }
        // Its own statement: the guard would otherwise live through the `match`.
        let admission = self
            .queue
            .lock()
            .admit(JobEnvelope { job, completion }, self.limits);
        match admission {
            Admission::Queued => self.has_work.notify_one(),
            Admission::QueuedForNewWorker => {
                self.has_work.notify_one();
                self.grow();
            }
            Admission::Refused(refused) => {
                let outcome = OffloadOutcome::refused_by_a_full_queue();
                self.announce(refused.completion, outcome);
            }
        }
    }

    /// Start the worker [`Queue::admit`] counted. When the platform refuses the thread, the
    /// job waits for a worker that exists.
    fn grow(self: &Arc<Self>) {
        if spawn_worker(self, usize::MAX).is_none() {
            self.queue.lock().workers -= 1;
        }
    }

    /// Publish a job's outcome and wake whoever parks on it. The outcome comes first, so a
    /// woken waiter always finds it; a missed notify costs at most the park's `MAX_PARK`.
    fn announce(&self, completion: Completion, outcome: OffloadOutcome) {
        let broadcasts = completion.broadcasts();
        completion.finish(outcome);
        if broadcasts {
            // Falls with the notify, never before: `has_pending` reads true
            // until the wake it promises has been sent.
            self.in_flight.fetch_sub(1, Ordering::Relaxed);
            let _guard = self.completed_lock.lock();
            self.completed.notify_all();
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

/// Whether the pool was asked to stop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shutdown {
    Requested,
    NotRequested,
}

impl Shutdown {
    /// The pool's current verdict.
    fn of(pool: &Pool) -> Self {
        if pool.shutdown.load(Ordering::Acquire) {
            Self::Requested
        } else {
            Self::NotRequested
        }
    }

    /// Whether a worker that found the queue empty should keep waiting. A
    /// queued job is always drained before a worker exits, even mid-shutdown:
    /// the worker pops before it asks.
    fn keeps_waiting(self) -> bool {
        self == Self::NotRequested
    }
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
        if !Shutdown::of(pool).keeps_waiting() {
            q.workers -= 1;
            return Idle::Leave;
        }
        q.idle += 1;
        let since = crate::os_time::Monotonic::now();
        pool.has_work.wait_for(&mut q, IDLE_RETIRE);
        q.idle -= 1;
        let idled = crate::os_time::Monotonic::now().saturating_duration_since(since);
        if q.jobs.is_empty() && idled >= IDLE_RETIRE && q.workers > pool.limits.kept_workers {
            q.workers -= 1;
            return Idle::Leave;
        }
    }
}

/// One worker's lifetime: block for a job, run it, repeat.
///
/// On the way out a worker runs [`thread_teardown::run`], the stand-in for the
/// destructors its thread-local recyclers deliberately lack.
fn worker_loop(pool: Arc<Pool>) {
    while let Idle::Run(JobEnvelope { job, completion }) = next_job(&pool) {
        let outcome = completion.run_if_awaited(job);
        pool.announce(completion, outcome);
    }
    thread_teardown::run();
}

#[cfg(test)]
#[path = "pool_tests.rs"]
mod tests;
