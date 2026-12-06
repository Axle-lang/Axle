//! The handoff round, driven end to end on a carrier this thread owns.
//!
//! Each test spawns a real task, lets this thread's own frame be its carrier,
//! and drives the carrier with a deadline — a kick that never reaches the inbox
//! leaves the task parked for good, and an unbounded drive would turn that into
//! a hung test run instead of a red one.

use alloc::sync::Arc;
use core::ptr;
use core::sync::atomic::{AtomicI64, AtomicUsize, Ordering};
use std::net::{TcpListener, TcpStream};
use std::thread;
use std::time::{Duration, Instant};

use axle_common::abi::{ASYNC_STATE_DONE, ASYNC_STATE_START};

use super::hand_off_blocking;
use super::handoff::submit;
use crate::carrier::{axle_await, axle_task_spawn, settle_round};
use crate::coro::consume::{try_consume, Consume};
use crate::coro::create::axle_coro_create;
use crate::coro::{OffloadOutcome, PollInterest, RawSocketHandle};
use crate::exception::{axle_has_exception, take_pending_exception_pair, throw_native_str};
use crate::inbox::{
    has_outstanding, park_on_inbox, take_posted, with_existing_inbox, CarrierInbox, Loan,
};
use crate::io_poller::{self, Armed};
use crate::spawn_args::axle_spawn_args_alloc;
use crate::sync::{Condvar, Mutex};
use crate::task::tcb::ResultRelease;
use crate::wait::TaskSemaphore;

/// How long a drive may take before a lost kick is called a hang.
const DRIVE_BUDGET: Duration = Duration::from_secs(5);

/// How long a job or a poster takes before it answers — long enough that a
/// park which does not wait goes round its loop many times first.
const JOB_MILLIS: u64 = 30;

/// The ceiling the park tests give a park: far beyond anything a passing run
/// takes, so a park still running at it is one its wake never ended. It bounds
/// the failing run only.
const WAKE_CEILING: Duration = Duration::from_secs(10);

/// How many times a park test may go round before the park is called a spin. A
/// park that waits goes round once, or twice on a spurious wakeup; one that
/// returns at once goes round thousands of times while the job sleeps.
const SPIN_ROUNDS: u32 = 1000;

/// Drive this thread's carrier until `handle` resolves or [`DRIVE_BUDGET`]
/// runs out.
///
/// What `crate::carrier::axle_await` does from a frame that is not a task, with
/// the deadline a test needs and a program does not.
fn drive_until(handle: i64) -> Option<i64> {
    let deadline = Instant::now() + DRIVE_BUDGET;
    while Instant::now() < deadline {
        if let Consume::Value(value) = try_consume(handle) {
            return Some(value);
        }
        if !crate::carrier::run_step() {
            crate::coro_scheduler::park_idle();
        }
    }
    None
}

/// The round trip: a task submits, the worker runs it, the carrier's drain
/// files the result, and the task resumes holding it.
#[test]
fn test_a_task_resumes_with_the_result_its_worker_published() {
    extern "C" fn hand_off(_arg: *mut u8) -> i64 {
        let handle = submit(|| OffloadOutcome::ok(41));
        // SAFETY: `handle` was minted by the submit just above, on this
        // thread's carrier — the only carrier this task can run on.
        (unsafe { axle_await(handle) }) + 1
    }

    // SAFETY: the entry is this test's own, takes no argument, and the null
    // pointer is never read.
    let handle = unsafe { axle_task_spawn(hand_off, ptr::null_mut()) };
    assert_ne!(handle, 0, "the carrier hosts a task");
    assert_eq!(
        drive_until(handle),
        Some(42),
        "the task must resume holding the result its worker published"
    );
}

static SIBLING_RAN: AtomicUsize = AtomicUsize::new(0);
static SIBLING_SEEN_AT_RESUME: AtomicUsize = AtomicUsize::new(0);

/// The carrier keeps running the tasks it holds while the first is off it.
///
/// The reading is taken as the first task resumes: a carrier that blocked its
/// own thread on the completion would leave the sibling unrun at exactly that
/// point, which is what makes this observable.
#[test]
fn test_a_sibling_task_runs_while_the_first_is_off_the_carrier() {
    extern "C" fn sibling(_arg: *mut u8) -> i64 {
        SIBLING_RAN.fetch_add(1, Ordering::SeqCst);
        0
    }

    extern "C" fn first(_arg: *mut u8) -> i64 {
        let handle = submit(|| {
            thread::sleep(Duration::from_millis(JOB_MILLIS));
            OffloadOutcome::ok(1)
        });
        // Spawned before the park, so the carrier holds it for the whole time
        // this task is off the thread.
        // SAFETY: the entry is this test's own and the null is never read.
        let spawned = unsafe { axle_task_spawn(sibling, ptr::null_mut()) };
        assert_ne!(spawned, 0, "the carrier hosts a second task");
        // SAFETY: `handle` was minted by the submit just above, on this
        // thread's carrier.
        let value = unsafe { axle_await(handle) };
        SIBLING_SEEN_AT_RESUME.store(SIBLING_RAN.load(Ordering::SeqCst), Ordering::SeqCst);
        value + 1
    }

    // SAFETY: the entry is this test's own and the null is never read.
    let handle = unsafe { axle_task_spawn(first, ptr::null_mut()) };
    assert_eq!(drive_until(handle), Some(2));
    assert_eq!(
        SIBLING_SEEN_AT_RESUME.load(Ordering::SeqCst),
        1,
        "the sibling must have run before the first task resumed — a carrier \
         that blocked its own thread would show 0 here"
    );
}

static OUTER_SIBLING_RAN: AtomicUsize = AtomicUsize::new(0);

/// A thread that is not a task but has filed work drives its carrier rather
/// than making the boundary call in place.
///
/// The shape is a `main` that spawned: "not a task" alone would read as
/// "nothing to starve", and the filed task is what a call in place starves. No
/// carrier step runs on the in-place path, so the counter stays 0 there.
#[test]
fn test_a_handoff_from_a_thread_with_a_sibling_filed_drives_it() {
    extern "C" fn sibling(_arg: *mut u8) -> i64 {
        OUTER_SIBLING_RAN.fetch_add(1, Ordering::SeqCst);
        0
    }

    extern "C" fn slow_boundary(_arg: *mut u8) -> i64 {
        thread::sleep(Duration::from_millis(JOB_MILLIS));
        7
    }

    // SAFETY: the entry is this test's own, takes no argument, and the null
    // pointer is never read.
    let sibling_handle = unsafe { axle_task_spawn(sibling, ptr::null_mut()) };
    assert_ne!(sibling_handle, 0, "the carrier hosts the sibling");

    let value =
        hand_off_blocking(|| slow_boundary(ptr::null_mut())).expect("the boundary answers a value");
    assert_eq!(value, 7, "the boundary's result must reach the caller");
    assert_eq!(
        OUTER_SIBLING_RAN.load(Ordering::SeqCst),
        1,
        "the filed sibling must run while the boundary is held — a call made in \
         place leaves the carrier unstepped and shows 0 here"
    );

    assert_eq!(
        drive_until(sibling_handle),
        Some(0),
        "the sibling the drive already ran is the one the caller now consumes"
    );
}

/// How many times the resume test's sibling ran.
static RESUMED_SIBLING_RAN: AtomicUsize = AtomicUsize::new(0);

/// What that counter read at the instant the door answered, inside the resume.
static RESUMED_SIBLING_RAN_AT_DOOR_RETURN: AtomicUsize = AtomicUsize::new(0);

/// The `RESUMING` value the resume body saw.
static RESUMING_SEEN: AtomicI64 = AtomicI64::new(0);

/// The same reading, taken from a coroutine's resume instead of a plain frame.
///
/// The frame is a **real** resume, registered with [`axle_coro_create`] and
/// driven by the carrier's own round — `RESUMING` is asserted, not posed. The
/// counter is read as the door answers, before any later drive could run the
/// sibling: a call made in place gives it no turn and reads 0.
#[test]
fn test_may_run_in_place_from_a_resume_with_a_sibling_filed_drives_it() {
    // The frame's one word: the state field the round reads.
    const FRAME_BYTES: i64 = 8;

    extern "C" fn sibling(_arg: *mut u8) -> i64 {
        RESUMED_SIBLING_RAN.fetch_add(1, Ordering::SeqCst);
        0
    }

    extern "C" fn slow_boundary(_arg: *mut u8) -> i64 {
        thread::sleep(Duration::from_millis(JOB_MILLIS));
        7
    }

    extern "C" fn resume(frame: *mut u8) -> i64 {
        RESUMING_SEEN.store(crate::coro::RESUMING.with(|r| r.get()), Ordering::SeqCst);
        let value = hand_off_blocking(|| slow_boundary(ptr::null_mut()))
            .expect("the boundary answers a value");
        // Read at the instant the door answered, before the drive that follows
        // this resume could give the sibling a turn.
        let ran = RESUMED_SIBLING_RAN.load(Ordering::SeqCst);
        RESUMED_SIBLING_RAN_AT_DOOR_RETURN.store(ran, Ordering::SeqCst);
        // SAFETY: the frame is the `FRAME_BYTES` allocation made below, whose
        // word 0 this resume alone writes and the round reads back.
        unsafe { *(frame as *mut i64) = ASYNC_STATE_DONE };
        value
    }

    RESUMED_SIBLING_RAN.store(0, Ordering::SeqCst);
    RESUMED_SIBLING_RAN_AT_DOOR_RETURN.store(0, Ordering::SeqCst);
    RESUMING_SEEN.store(0, Ordering::SeqCst);

    // SAFETY: the entry is this test's own, takes no argument, and the null
    // pointer is never read.
    let sibling_handle = unsafe { axle_task_spawn(sibling, ptr::null_mut()) };
    assert_ne!(sibling_handle, 0, "the carrier hosts the sibling");

    // SAFETY: `axle_spawn_args_alloc` answers a block of the size asked for or
    // null — asserted below — and only this test writes its word 0.
    let frame = unsafe { axle_spawn_args_alloc(FRAME_BYTES) };
    assert!(!frame.is_null(), "the frame allocator answers a block");
    // SAFETY: `frame` is the `FRAME_BYTES` block just allocated.
    unsafe { *(frame as *mut i64) = ASYNC_STATE_START };

    // SAFETY: `resume` and `frame` are this test's own, with the frame's word 0
    // already laid; ownership of the frame passes to the runtime.
    let machine = unsafe { axle_coro_create(resume, frame, FRAME_BYTES, ptr::null(), 0, 0, None) };
    assert_ne!(machine, 0, "the machine is registered");
    assert_eq!(
        drive_until(machine),
        Some(7),
        "the machine must finish with the value the boundary answered"
    );
    assert_eq!(
        RESUMING_SEEN.load(Ordering::SeqCst),
        machine,
        "the round must enter the machine under its own RESUMING id — the frame \
         this test pins is a resume frame, not a plain one"
    );
    assert_eq!(
        RESUMED_SIBLING_RAN_AT_DOOR_RETURN.load(Ordering::SeqCst),
        1,
        "the filed sibling must run before the door answers — a call made in \
         place keeps the thread in the kernel for the boundary's whole sleep \
         and shows 0 here"
    );
    assert_eq!(
        drive_until(sibling_handle),
        Some(0),
        "the sibling the drive already ran is the one the caller now consumes"
    );
}

/// The value the offloaded closure answers once its sibling has released it.
const LATCH_RELEASED: i64 = 41;

/// The value it answers when no sibling ever did — the reading a call made in
/// place produces, since the carrier that holds the sibling is inside the
/// closure for the whole wait.
const LATCH_NEVER_RELEASED: i64 = -1;

/// How long the closure waits for its sibling. It bounds the *broken* run: made
/// in place, nothing can release the closure, and a wait without a deadline
/// would hand the suite a hung test instead of a red one.
const LATCH_BUDGET: Duration = Duration::from_millis(250);

/// What a task answers when the door came back with no value. No reading a
/// released latch can produce and no reading a value it produced can either, so
/// the drive can tell "the door answered `None`" from every answer it witnesses.
const DOOR_ANSWERED_NONE: i64 = -2;

static LATCH_LOCK: Mutex<bool> = Mutex::new(false);
static LATCH_RELEASE: Condvar = Condvar::new();

/// The Rust-level door takes a blocking closure off the carrier, and a sibling
/// task is what ends the block.
///
/// The closure blocks until the sibling, spawned on the same carrier, releases
/// it — so a value comes back only if the carrier ran the sibling meanwhile. A
/// call made in place answers [`LATCH_NEVER_RELEASED`].
#[test]
fn test_hand_off_blocking_frees_the_carrier_for_a_sibling() {
    extern "C" fn release(_arg: *mut u8) -> i64 {
        let mut released = LATCH_LOCK.lock();
        *released = true;
        LATCH_RELEASE.notify_all();
        0
    }

    extern "C" fn blocked(_arg: *mut u8) -> i64 {
        // Spawned before the door call, so the carrier holds it for the whole
        // time this task is off the thread.
        // SAFETY: the entry is this test's own and the null is never read.
        let spawned = unsafe { axle_task_spawn(release, ptr::null_mut()) };
        assert_ne!(spawned, 0, "the carrier hosts a second task");
        hand_off_blocking(|| {
            let mut released = LATCH_LOCK.lock();
            let deadline = Instant::now() + LATCH_BUDGET;
            while !*released && Instant::now() < deadline {
                LATCH_RELEASE.wait_for(&mut released, Duration::from_millis(5));
            }
            if *released {
                LATCH_RELEASED
            } else {
                LATCH_NEVER_RELEASED
            }
        })
        .unwrap_or(DOOR_ANSWERED_NONE)
    }

    *LATCH_LOCK.lock() = false;
    // SAFETY: the entry is this test's own and the null is never read.
    let handle = unsafe { axle_task_spawn(blocked, ptr::null_mut()) };
    assert_ne!(handle, 0, "the carrier hosts a task");
    assert_eq!(
        drive_until(handle),
        Some(LATCH_RELEASED),
        "the sibling must run while the blocking closure is off the carrier — a \
         call made in place holds the whole thread, so nothing releases the \
         closure and it answers {LATCH_NEVER_RELEASED}"
    );
}

/// The class and the message the raise test's closure raises with.
const RAISED_CLASS: &str = "IllegalStateException";
const RAISED_MESSAGE: &str = "raised off the carrier";

/// Where the raise test's task parks what the door answered.
///
/// The task's own result cannot carry that reading: a task which raised is
/// answered `0` by the machinery that consumes it, in place of the value its
/// entry returned — so the channel the reading needs is one the raise does not
/// clobber. Held at [`ANSWER_NOT_WRITTEN`] until the task writes it, so a task
/// that never ran is not read as a task that answered `None`.
static DOOR_ANSWER: AtomicI64 = AtomicI64::new(ANSWER_NOT_WRITTEN);

/// What [`DOOR_ANSWER`] holds until a task writes it — not a value the door can
/// answer, and not the value the closure below returns.
const ANSWER_NOT_WRITTEN: i64 = i64::MIN;

/// A closure that raised hands back no value, and the raise is waiting in this
/// thread's slot for the poll its caller makes.
///
/// The second reading is what makes the first honest: `None` with an empty slot
/// leaves the caller nothing to propagate. Class and message are asserted
/// together because the whole pair must cross from the worker's slot to this
/// thread's.
#[test]
fn test_hand_off_blocking_answers_none_for_a_raise_and_arms_the_pair() {
    extern "C" fn raises(_arg: *mut u8) -> i64 {
        let answered = hand_off_blocking(|| {
            // A raise arms this worker's slot and returns; the value below is
            // what the door would hand back if it never looked.
            // SAFETY: touches only this worker's own exception slot.
            unsafe { throw_native_str(RAISED_CLASS, RAISED_MESSAGE) };
            7
        })
        .unwrap_or(DOOR_ANSWERED_NONE);
        DOOR_ANSWER.store(answered, Ordering::SeqCst);
        0
    }

    DOOR_ANSWER.store(ANSWER_NOT_WRITTEN, Ordering::SeqCst);
    // SAFETY: the entry is this test's own and the null is never read.
    let handle = unsafe { axle_task_spawn(raises, ptr::null_mut()) };
    assert_ne!(handle, 0, "the carrier hosts a task");
    // A raising task is answered `0`; the reading arrives through `DOOR_ANSWER`.
    let _ = drive_until(handle);
    assert_eq!(
        DOOR_ANSWER.load(Ordering::SeqCst),
        DOOR_ANSWERED_NONE,
        "a raise leaves no value to hand back, so the door answers None rather \
         than the value its closure returned"
    );
    // SAFETY: reads this thread's own slot, without consuming it.
    assert!(
        unsafe { axle_has_exception() },
        "None is only honest with the pair armed — the caller's own poll is \
         where the raise is read"
    );
    // SAFETY: takes this thread's own slot, which the assertion above leaves
    // armed and this take is the last owner of.
    let (class, message) = unsafe { take_pending_exception_pair() }
        .expect("the raise that made the door answer None must be the pair");
    assert_eq!(class, RAISED_CLASS);
    assert_eq!(message, RAISED_MESSAGE);
}

/// The park waits for this carrier's own kick, and wakes on it.
///
/// Neither assertion reads a duration against the job's: the park is given a
/// ceiling far beyond anything the run can take, so a park the kick did not end
/// is one that outlives [`WAKE_CEILING`], and one that does not park at all is
/// one the loop below goes round [`SPIN_ROUNDS`] times before the job is done.
/// Which door the scheduler's idle park picks for an outstanding handoff is
/// pinned beside the choice itself, in `coro_scheduler`'s tests.
#[test]
fn test_the_park_wakes_on_the_kick_before_its_ceiling() {
    let handle = submit(|| {
        thread::sleep(Duration::from_millis(JOB_MILLIS));
        OffloadOutcome::ok(7)
    });
    assert!(has_outstanding(), "a submitted handoff is outstanding");

    let start = Instant::now();
    let mut parks = 0;
    while !settle_round() {
        assert!(
            parks < SPIN_ROUNDS,
            "the park returned without waiting on the inbox"
        );
        park_on_inbox(WAKE_CEILING);
        parks += 1;
        assert!(
            start.elapsed() < WAKE_CEILING,
            "the park waited out its ceiling instead of waking on the kick"
        );
    }
    assert!(matches!(try_consume(handle), Consume::Value(7)));
    assert!(
        !has_outstanding(),
        "settling the handoff must clear the count, or every later park of this \
         carrier pays the long ceiling for a handoff already settled"
    );
}

/// The word an idle step reads before it takes the inbox's lock: raised by
/// every push, cleared by the asking, and raised again by a push after the
/// clear — so a step that finds it down has nothing to drain, and a push it
/// missed is the next step's.
#[test]
fn test_take_posted_answers_every_push_and_only_pushes() {
    let inbox = CarrierInbox::new();
    assert!(!inbox.take_posted(), "nothing was posted to a fresh inbox");
    inbox.kick(1);
    assert!(inbox.take_posted(), "a kick is something to drain");
    assert!(!inbox.take_posted(), "the answer is cleared by the asking");
    inbox.post_wake(2);
    assert!(inbox.take_posted(), "a carried wake is something to drain");
    inbox.post_loan(Loan::Completed {
        handle: 3,
        result: 0,
        exception: None,
        release: ResultRelease::NONE,
    });
    assert!(inbox.take_posted(), "a loan's result is something to drain");
    inbox.nudge();
    assert!(!inbox.take_posted(), "a nudge carries nothing to drain");
    assert_eq!(
        inbox.drain(),
        vec![1],
        "the kick is still queued for the drain"
    );
    assert_eq!(inbox.take_woken(), vec![2]);
    assert_eq!(inbox.take_loans().len(), 1);
}

/// A thread with no inbox has had nothing posted to it, and asking does not
/// build one.
#[test]
fn test_take_posted_on_a_thread_without_an_inbox_is_false() {
    thread::spawn(|| {
        assert!(!take_posted());
        assert!(
            with_existing_inbox(|_| ()).is_none(),
            "asking built an inbox"
        );
    })
    .join()
    .expect("the probing thread joins");
}

/// A live socket pair on the loopback, so an fd can be armed that never fires.
fn socket_pair() -> (TcpStream, TcpStream) {
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("a loopback listener");
    let port = listener
        .local_addr()
        .expect("the listener's address")
        .port();
    let client = TcpStream::connect(("127.0.0.1", port)).expect("the loopback connection");
    let (server, _) = listener.accept().expect("the accepted connection");
    (client, server)
}

/// The raw handle the reactor registers for `stream`.
#[cfg(unix)]
fn handle_of(stream: &TcpStream) -> RawSocketHandle {
    use std::os::fd::AsRawFd;
    stream.as_raw_fd()
}

/// See the unix arm above.
#[cfg(not(unix))]
fn handle_of(stream: &TcpStream) -> RawSocketHandle {
    use std::os::windows::io::AsRawSocket;
    stream.as_raw_socket()
}

/// A frame parked in the event queue is woken by a release, not by the queue's
/// timeout.
///
/// With an fd armed the idle park blocks in the kernel's event queue, out of a
/// condvar's reach: without the notifier every release waits out the ceiling.
/// The armed fd never fires, so only the release can end the park early.
#[test]
fn test_frame_wait_with_an_armed_fd_is_woken_by_a_release() {
    const ROUNDS: usize = 40;
    const KEY: i64 = 0xF_0001;
    static TO_PEER: TaskSemaphore = TaskSemaphore::new(0);
    static TO_HERE: TaskSemaphore = TaskSemaphore::new(0);

    let (client, _server) = socket_pair();
    let interest = PollInterest {
        socket: handle_of(&client),
        write: false,
    };
    assert_eq!(io_poller::arm(KEY, interest), Armed::Watching);

    let peer = thread::spawn(|| {
        for _ in 0..ROUNDS {
            assert_eq!(TO_PEER.acquire(), Ok(()));
            TO_HERE.release();
        }
    });
    let start = Instant::now();
    for _ in 0..ROUNDS {
        TO_PEER.release();
        assert_eq!(TO_HERE.acquire(), Ok(()));
    }
    let took = start.elapsed();
    peer.join().expect("the peer thread joins");
    io_poller::disarm_key(KEY, interest.socket);
    io_poller::teardown();

    assert!(
        took < Duration::from_secs(1),
        "{ROUNDS} round trips took {took:?}: each release waited out the park's ceiling"
    );
}

/// The park wakes on a wake a peer carried here.
///
/// A park whose emptiness test skipped the wake queue would sleep out its
/// ceiling with the wake in hand — delivered, but a ceiling late, which no other
/// test shows. The bounds are the kick test's: no duration is read against the
/// poster's.
#[test]
fn test_the_park_wakes_on_a_carried_wake_before_its_ceiling() {
    const HANDLE: i64 = 9001;
    let inbox = Arc::new(CarrierInbox::new());
    let poster = Arc::clone(&inbox);
    let posting = thread::spawn(move || {
        thread::sleep(Duration::from_millis(JOB_MILLIS));
        poster.post_wake(HANDLE);
    });

    let start = Instant::now();
    let mut parks = 0;
    let mut woken = Vec::new();
    while woken.is_empty() {
        assert!(
            parks < SPIN_ROUNDS,
            "the park returned without waiting on the inbox"
        );
        inbox.wait(WAKE_CEILING);
        parks += 1;
        assert!(
            start.elapsed() < WAKE_CEILING,
            "the park waited out its ceiling instead of waking on the carried wake"
        );
        woken = inbox.take_woken();
    }
    posting.join().expect("the posting thread joins");

    assert_eq!(
        woken,
        vec![HANDLE],
        "the queue a round applies is what the park was woken for"
    );
    assert!(
        !inbox.has_outstanding(),
        "taking the wake must clear the count, or the next park of this carrier \
         waits on an inbox it believes still owes it work"
    );
}
