//! The pool driven apart from the process-wide one: growth, shutdown, the bound on its
//! queue and the jobs nobody waits for.

// `sleep` only. A thread is created through `crate::os_thread`, never
// `std::thread::spawn` — see that module for why naming it anywhere in
// this crate is not free.
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::thread;
use std::time::Instant;

use axle_common::lang::exception_name as exception_class_name;

use super::*;

/// How long a wait may last before the test calls it lost. Bounds a failing run only.
const CEILING: Duration = Duration::from_secs(20);

fn wait_until_finished(slot: &OffloadSlot) {
    let start = Instant::now();
    while !slot.is_finished() {
        assert!(start.elapsed() < CEILING, "the job was never announced");
        thread::yield_now();
    }
}

/// A pool that keeps `kept_workers` and grows like the process-wide one.
fn workers(kept_workers: usize) -> PoolLimits {
    PoolLimits {
        kept_workers,
        ..PoolLimits::PROCESS_WIDE
    }
}

/// One worker held by a job that ends when the test says so, and room for `queued_jobs`
/// more behind it.
struct HeldPool {
    pool: Arc<Pool>,
    handles: Vec<JoinHandle<()>>,
    release: Sender<()>,
}

impl HeldPool {
    fn with_room_for(queued_jobs: usize) -> Self {
        let (pool, handles) = Pool::start(PoolLimits {
            kept_workers: 1,
            most_workers: 1,
            queued_jobs,
        });
        let (release, held): (Sender<()>, Receiver<()>) = mpsc::channel();
        let (started, running) = mpsc::channel();
        let slot = Arc::new(OffloadSlot::new());
        let job = Box::new(move || {
            started.send(()).expect("the test waits for the start");
            // An error is the test gone: the worker is free either way.
            let _ = held.recv();
            OffloadOutcome::ok(0)
        });
        pool.submit(job, Arc::clone(&slot));
        running
            .recv_timeout(CEILING)
            .expect("the worker takes the job");
        Self {
            pool,
            handles,
            release,
        }
    }

    /// Queue a job that says it ran, and answer the slot its caller waits on.
    fn submit_witness(&self, ran: &Arc<AtomicUsize>) -> Arc<OffloadSlot> {
        let slot = Arc::new(OffloadSlot::new());
        let ran = Arc::clone(ran);
        let job = Box::new(move || {
            ran.fetch_add(1, Ordering::SeqCst);
            OffloadOutcome::ok(1)
        });
        self.pool.submit(job, Arc::clone(&slot));
        slot
    }

    /// Free the worker and wait for it to have gone through the whole queue.
    fn drain(self) {
        self.release
            .send(())
            .expect("the worker is held by the job");
        self.pool.request_shutdown();
        for handle in self.handles {
            handle
                .join()
                .expect("the worker drains the queue and leaves");
        }
        assert!(!self.pool.has_pending(), "every job was announced");
    }
}

#[test]
fn test_keeps_waiting_exits_on_shutdown_even_with_an_empty_queue() {
    assert!(Shutdown::NotRequested.keeps_waiting());
    assert!(!Shutdown::Requested.keeps_waiting());
}

#[test]
fn shutdown_unblocks_a_worker_parked_on_an_empty_queue() {
    // An isolated pool, independent of the process-wide singleton
    // `pool()` uses — safe to shut down without disturbing any other
    // test that calls `register_offload` concurrently.
    let (pool, handles) = Pool::start(workers(2));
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

    static STARTED: AtomicUsize = AtomicUsize::new(0);
    const JOBS: usize = 3;

    let (pool, _handles) = Pool::start(workers(1));
    let slots: Vec<Arc<OffloadSlot>> = (0..JOBS).map(|_| Arc::new(OffloadSlot::new())).collect();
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
    let (pool, handles) = Pool::start(workers(1));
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

/// Past the bound a call is answered at once, on the thread that made it, with the class a
/// blocking verb declares; what was already queued is served.
#[test]
fn test_enqueue_past_the_bound_refuses_with_an_io_exception() {
    const ROOM: usize = 3;
    let held = HeldPool::with_room_for(ROOM);
    let ran = Arc::new(AtomicUsize::new(0));
    let queued: Vec<_> = (0..ROOM).map(|_| held.submit_witness(&ran)).collect();
    let refused = held.submit_witness(&ran);

    assert!(queued.iter().all(|slot| !slot.is_finished()));
    let outcome = refused.take().expect("a refusal is published at once");
    let (class, message) = outcome.error.expect("a refusal is an error");
    assert_eq!(class, exception_class_name::IO_EXCEPTION);
    assert!(message.contains("waiting for a worker"), "{message}");

    held.drain();
    assert_eq!(
        ran.load(Ordering::SeqCst),
        ROOM,
        "the refused job never ran"
    );
    assert!(queued.iter().all(|slot| slot.is_finished()));
}

/// The bound is on what waits, not on what was ever submitted: a queue that emptied takes
/// jobs again.
#[test]
fn test_enqueue_after_a_refusal_accepts_once_the_queue_has_room() {
    let held = HeldPool::with_room_for(1);
    let ran = Arc::new(AtomicUsize::new(0));
    let first = held.submit_witness(&ran);
    assert!(
        held.submit_witness(&ran).is_finished(),
        "no room for a second"
    );

    held.release
        .send(())
        .expect("the worker is held by the job");
    wait_until_finished(&first);
    let third = held.submit_witness(&ran);
    wait_until_finished(&third);
    assert_eq!(third.take().map(|o| o.result), Some(1));
    held.pool.request_shutdown();
}

/// A refused hand-off is kicked like a finished one: the carrier's count of what it waits
/// for would otherwise never fall.
#[test]
fn test_a_refused_handoff_kicks_its_carrier() {
    const HANDLE: i64 = 9;
    let held = HeldPool::with_room_for(1);
    let ran = Arc::new(AtomicUsize::new(0));
    let _queued = held.submit_witness(&ran);
    let inbox = Arc::new(CarrierInbox::new());
    let slot = Arc::new(OffloadSlot::new());
    let job = Box::new(|| OffloadOutcome::ok(1));
    held.pool
        .submit_handoff(job, Arc::clone(&slot), Arc::clone(&inbox), HANDLE);

    assert!(slot.take().is_some_and(|o| o.error.is_some()));
    assert_eq!(inbox.drain(), [HANDLE], "nobody told the carrier");
    held.drain();
}

/// A job whose wait was given up while it was queued is dropped, with all it holds; its
/// neighbours run.
#[test]
fn test_a_queued_job_nobody_waits_for_never_runs() {
    let held = HeldPool::with_room_for(8);
    let ran = Arc::new(AtomicUsize::new(0));
    let before = held.submit_witness(&ran);
    let given_up = Arc::new(AtomicUsize::new(0));
    drop(held.submit_witness(&given_up));
    let after = held.submit_witness(&ran);

    held.drain();
    assert_eq!(given_up.load(Ordering::SeqCst), 0, "it ran for nobody");
    assert_eq!(Arc::strong_count(&given_up), 1, "what it held is released");
    assert_eq!(ran.load(Ordering::SeqCst), 2);
    assert!(before.is_finished() && after.is_finished());
}

/// Given up once it runs, a job goes to its end: a syscall has effects its worker cannot
/// take back.
#[test]
fn test_a_running_job_nobody_waits_for_goes_to_its_end() {
    let (pool, handles) = Pool::start(workers(1));
    let (go, wait) = mpsc::channel::<()>();
    let (started, running) = mpsc::channel();
    let (ended, end) = mpsc::channel();
    let slot = Arc::new(OffloadSlot::new());
    let job = Box::new(move || {
        started.send(()).expect("the test waits for the start");
        wait.recv().expect("the test lets it go on");
        ended.send(()).expect("the test waits for the end");
        OffloadOutcome::ok(0)
    });
    pool.submit(job, Arc::clone(&slot));
    running
        .recv_timeout(CEILING)
        .expect("the worker takes the job");
    drop(slot);
    go.send(()).expect("the job runs");
    end.recv_timeout(CEILING).expect("the job goes to its end");
    pool.request_shutdown();
    for handle in handles {
        handle.join().expect("the worker leaves");
    }
}
