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
//! The pool's own [`Pool`] type carries no dependency on the process-wide
//! singleton: [`Pool::start`] returns an independently owned, independently
//! shut-downable instance. [`pool()`] is the one production caller, lazily
//! starting the process-wide pool the first offload ever needs; the tests
//! below start their own throwaway instances to exercise queuing and
//! shutdown without touching that shared singleton.

use crate::coro::types::ResultDrop;
use crate::task_table::TaskEntry;
use crate::thread::{next_handle, with_tasks};
use axle_common::lang::exception_name as exception_class_name;
use parking_lot::{Condvar, Mutex};
use std::collections::VecDeque;
use std::panic::AssertUnwindSafe;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};
use std::thread;
use std::time::Duration;

/// Persistent worker-thread count for the blocking-offload pool. Matches
/// libuv's `UV_THREADPOOL_SIZE` default: enough concurrent blocking ops
/// (file/DNS/HTTP) in flight to keep the event loop's own thread free,
/// without paying for an OS thread per call. Internal to this pool, not a
/// routing threshold shared between sema and codegen, so it stays a local
/// `const` rather than an `axle_common::limits` entry (CONV-007 governs the
/// cross-phase case only).
const OFFLOAD_POOL_SIZE: usize = 4;

/// What a blocking offload produced. Errors carry the exception class +
/// message so the consuming thread can raise them — the offload thread's own
/// exception slot dies with its TLS.
///
/// `result` is a **widened** value, exactly like [`TaskEntry::Done`]'s: an
/// `i64` that may be a scalar or an owned pointer, and Rust cannot tell which.
/// `error`'s `String`s free themselves; `result` does not, so the outcome
/// carries how to release it. Whoever builds one says which it is by choosing
/// the constructor — see [`Self::ok`] and [`Self::ok_string`].
pub struct OffloadOutcome {
    pub result: i64,
    pub error: Option<(String, String)>,
    /// How `result` must be released if nothing consumes it. Read only by
    /// [`OffloadSlot`]'s `Drop`; a normal `await` takes the outcome and hands
    /// the value to the program, which owns it from there.
    pub(crate) result_drop: ResultDrop,
}

impl OffloadOutcome {
    /// Successful outcome carrying a **plain scalar** `result` — a count, a
    /// status, a zero. Nothing to release.
    ///
    /// A job handing out an owned pointer must use [`Self::ok_string`] instead,
    /// or the buffer leaks whenever the future is cancelled rather than awaited.
    pub fn ok(result: i64) -> Self {
        Self {
            result,
            error: None,
            result_drop: ResultDrop::None,
        }
    }

    /// Successful outcome whose `result` is an **owned `AxleString` pointer**
    /// (`AxleString::into_raw_i64`) — the shape `Future<string>` offloads
    /// return.
    ///
    /// Separate constructor rather than a flag, because the two cases are not
    /// distinguishable from the `i64` and the job site is the only place that
    /// knows: naming it there is what keeps the release honest.
    pub fn ok_string(result: i64) -> Self {
        Self {
            result,
            error: None,
            result_drop: ResultDrop::String,
        }
    }

    /// Failed outcome: the consuming `await` will raise `class` with `message`.
    pub fn err(class: &str, message: String) -> Self {
        Self {
            result: 0,
            error: Some((class.to_string(), message)),
            result_drop: ResultDrop::None,
        }
    }
}

/// One job's completion slot: `None` until its worker publishes, `Some`
/// exactly once thereafter — a slot is written at most once, never rerun.
/// Shared between the submitting [`register_offload`] call (filed on
/// [`TaskEntry::Offload`]) and the pool worker that eventually completes it.
pub struct OffloadSlot {
    result: Mutex<Option<OffloadOutcome>>,
}

impl OffloadSlot {
    fn new() -> Self {
        Self {
            result: Mutex::new(None),
        }
    }

    /// Non-consuming readiness peek — `axle_future_is_done` and the
    /// consume path may call this any number of times before taking.
    pub(crate) fn is_finished(&self) -> bool {
        self.result.lock().is_some()
    }

    /// Take the published outcome. `None` only if called before the worker
    /// publishes; the write-once contract above means a caller that first
    /// observed [`Self::is_finished`] return `true` always gets `Some` here.
    pub(crate) fn take(&self) -> Option<OffloadOutcome> {
        self.result.lock().take()
    }
}

/// Release an outcome nobody took.
///
/// # Why the release lives here and not on the cancel path
///
/// `axle_future_cancel` drops the runtime's `Arc` while the pool worker may
/// still hold its own, so **either side can be the last one out** and the two
/// orderings are both ordinary:
///
/// - the worker published, dropped its `Arc`, and the cancel drops the last one;
/// - the cancel removed the entry first, and the worker publishes into a slot
///   only it still references, then drops it.
///
/// A release written into the cancel arm would close the first and miss the
/// second. `Drop` runs for whichever `Arc` is last, so it closes both with one
/// statement — and `take()` on the `await` path empties the slot before it can
/// ever get here, which is what makes this a release and not a double free.
///
/// What it releases is the same payload class [`TaskEntry::Done`] documents:
/// `result` is a widened `i64` with no `Drop` of its own, so a `Future<string>`
/// offload — `dnsResolveAsync`, the async HTTP fetches — leaks its buffer if
/// nothing does this. `ResultDrop::None` (every scalar job) is a no-op, and
/// every underlying primitive is null-safe, so a slot that never published
/// costs nothing.
impl Drop for OffloadSlot {
    fn drop(&mut self) {
        // `get_mut` rather than `lock`: `&mut self` proves no other reference
        // exists, so there is no one left to contend with.
        if let Some(outcome) = self.result.get_mut().take() {
            // SAFETY: the slot is being destroyed, so this is the only code
            // that will ever observe `result` — `take()` removes the outcome
            // on the consuming path, and a slot reaching `Drop` still holding
            // one is by construction a slot no `await` took.
            unsafe { outcome.result_drop.release(outcome.result) };
        }
    }
}

type Job = Box<dyn FnOnce() -> OffloadOutcome + Send + 'static>;

/// A queued job paired with the slot its result lands in.
struct JobEnvelope {
    job: Job,
    slot: Arc<OffloadSlot>,
}

/// A bounded pool of persistent worker threads draining a shared job queue.
/// Owns no global state itself — [`pool()`] lazily starts the one instance
/// production code uses, and a test may [`Pool::start`] its own to exercise
/// queuing or shutdown in isolation.
struct Pool {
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
    fn start(size: usize) -> (Arc<Self>, Vec<thread::JoinHandle<()>>) {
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
        // synchronised path from the first offloaded operation onwards.
        crate::thread::mark_threads_spawned();
        let handles = (0..size)
            .map(|i| {
                let p = pool.clone();
                thread::Builder::new()
                    .name(format!("axle-offload-{i}"))
                    .spawn(move || worker_loop(p))
                    .unwrap_or_else(|e| {
                        // A worker that fails to spawn would silently shrink
                        // the pool below the size its own constant promises
                        // callers.
                        crate::diag::abort_with_diag(format_args!(
                            "Axle runtime: failed to spawn offload pool worker {i}: {e}"
                        ))
                    })
            })
            .collect();
        (pool, handles)
    }

    /// Queue `job`/`slot` and wake one worker.
    fn submit(&self, job: Job, slot: Arc<OffloadSlot>) {
        self.in_flight.fetch_add(1, Ordering::Relaxed);
        {
            let mut q = self.queue.lock();
            q.push_back(JobEnvelope { job, slot });
        }
        self.has_work.notify_one();
    }

    /// `true` while at least one submitted job hasn't published yet.
    fn has_pending(&self) -> bool {
        self.in_flight.load(Ordering::Relaxed) > 0
    }

    /// Block on the completion `Condvar`, capped at `timeout`. See the
    /// module-level [`wait_for_completion`] free function for the full
    /// contract.
    fn wait_for_completion(&self, timeout: Duration) {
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
    fn request_shutdown(&self) {
        self.shutdown.store(true, Ordering::Release);
        let guard = self.queue.lock();
        self.has_work.notify_all();
        drop(guard);
    }
}

static POOL: OnceLock<Arc<Pool>> = OnceLock::new();

fn pool() -> &'static Arc<Pool> {
    POOL.get_or_init(|| Pool::start(OFFLOAD_POOL_SIZE).0)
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
                None => return,
            }
        };
        // Drain a stray raise left by a PREVIOUS job on this worker before
        // starting a new one — belt-and-braces alongside the post-job drain
        // below, so no job ever starts under another job's exception state.
        let _ = crate::coro_scheduler::capture_pending();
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
        let outcome = match std::panic::catch_unwind(AssertUnwindSafe(|| (envelope.job)())) {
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
        let _ = crate::coro_scheduler::capture_pending();
        *envelope.slot.result.lock() = Some(outcome);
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

/// Offload a blocking operation (file read, DNS lookup, HTTP round-trip) onto
/// the worker pool and return an awaitable `Future<T>` handle. Unlike a user
/// `spawn` `Task<T>`, the result is consumed with `await`, and a worker error
/// is raised on the consuming thread.
pub fn register_offload(work: impl FnOnce() -> OffloadOutcome + Send + 'static) -> i64 {
    let id = next_handle();
    let slot = Arc::new(OffloadSlot::new());
    pool().submit(Box::new(work), slot.clone());
    with_tasks(|t| t.insert_plain(id, TaskEntry::Offload(slot)));
    id
}

/// `true` while at least one offload job has been submitted but not yet
/// published. A worker only ever notifies [`wait_for_completion`]'s condvar
/// while this holds, so `crate::coro_scheduler`'s idle park checks it before
/// deciding whether the wait can pay off.
pub(crate) fn has_pending() -> bool {
    pool().has_pending()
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
    pool().wait_for_completion(timeout);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn await_slot(handle: i64) -> OffloadOutcome {
        let start = std::time::Instant::now();
        loop {
            let done = with_tasks(
                |t| matches!(t.get(&handle), Some(TaskEntry::Offload(slot)) if slot.is_finished()),
            );
            if done {
                break;
            }
            assert!(
                start.elapsed() < Duration::from_secs(5),
                "offload never completed"
            );
            thread::yield_now();
        }
        let Some(TaskEntry::Offload(slot)) = with_tasks(|t| t.remove(&handle)) else {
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
        let start = std::time::Instant::now();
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
