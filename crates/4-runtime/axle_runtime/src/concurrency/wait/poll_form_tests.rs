//! The `poll_*` form of every wait-list primitive, driven from a coroutine's
//! resume: refused, the machine is registered and yields; the release wakes it
//! to look again; a cancel gives it up rather than tearing it down; and once it
//! passes, no registration and no table row is left behind.
//!
//! Each machine runs one look, a `fn() -> Poll<()>` its frame names, so a test
//! is a primitive, a look over it and a release.

use core::mem;
use core::ptr;

use axle_common::abi::{MACHINE_STATE_DONE, MACHINE_STATE_START};

use crate::carrier::{axle_coro_await, axle_coro_launch};
use crate::channel::{Channel, Received, SendOutcome};
use crate::coro::consume::axle_coro_cancel;
use crate::coro::create::axle_coro_create;
use crate::coro::types::Listing;
use crate::coro_round::{axle_coro_start, run_one_round};
use crate::spawn_args::axle_spawn_args_alloc;
use crate::task_table::TaskEntry;
use crate::thread::with_tasks;

use super::{Poll, TaskLatch, TaskLock, TaskRwLock, TaskSemaphore};

/// What a machine that passed its look returns.
const PASSED: i64 = 7;
/// The state word of a machine waiting on its look.
const WAITING: i64 = 1;
/// The frame word carrying the look's address.
const LOOK_WORD: usize = 1;
/// The frame size, in words: the state, then the look.
const FRAME_WORDS: usize = 2;
/// The rounds a test drives before it calls a machine lost.
const ROUND_BUDGET: usize = 16;
/// The value the channel tests carry.
const CARRIED: i64 = 42;

/// One look at a primitive, from the machine's resume.
type Look = fn() -> Poll<()>;

/// A machine that asks its look at every resume until it answers ready.
extern "C" fn waits_on_its_look(frame: *mut u8) -> i64 {
    let words = frame as *mut i64;
    // SAFETY: word `LOOK_WORD` of a frame `machine_on` built holds a `Look`.
    let look = unsafe { mem::transmute::<usize, Look>(*words.add(LOOK_WORD) as usize) };
    match look() {
        Poll::Ready(()) => {
            // SAFETY: word 0 of the frame is the state word.
            unsafe { *words = MACHINE_STATE_DONE };
            PASSED
        }
        Poll::Pending => {
            // SAFETY: as above.
            unsafe { *words = WAITING };
            0
        }
    }
}

/// The size of a machine's frame, in bytes.
const FRAME_BYTES: i64 = (FRAME_WORDS * mem::size_of::<i64>()) as i64;

/// A frame of [`FRAME_BYTES`] for a machine that has not run, carrying `look`.
fn frame_carrying(look: Look) -> *mut u8 {
    // SAFETY: a fresh block of the size of the two words written.
    unsafe {
        let frame = axle_spawn_args_alloc(FRAME_BYTES);
        *(frame as *mut i64) = MACHINE_STATE_START;
        *(frame as *mut i64).add(LOOK_WORD) = look as usize as i64;
        frame
    }
}

/// A coroutine this frame calls, running `look`, at rest after its first look.
fn machine_on(look: Look) -> i64 {
    // SAFETY: the table takes the frame, which it owns and frees; the handle is
    // started at once on the thread that created it.
    unsafe {
        let handle = axle_coro_create(
            waits_on_its_look,
            frame_carrying(look),
            FRAME_BYTES,
            ptr::null(),
            0,
            0,
            None,
        );
        axle_coro_start(handle);
        handle
    }
}

/// A coroutine this frame spawns, a holder of its own, at rest after its first
/// look.
fn spawned_machine_on(look: Look) -> i64 {
    // SAFETY: as `machine_on`; no argument is owed a release.
    let handle = unsafe {
        axle_coro_launch(
            waits_on_its_look,
            frame_carrying(look),
            FRAME_BYTES,
            ptr::null(),
            0,
            0,
            None,
            ptr::null_mut(),
            None,
        )
    };
    run_one_round();
    handle
}

fn parked_on_a_wait_list(handle: i64) -> bool {
    with_tasks(|table| match table.get(&handle) {
        Some(TaskEntry::Coro(c)) => matches!(c.listing, Listing::Listed { .. }),
        _ => false,
    })
    .unwrap_or(false)
}

/// Drive rounds until `handle`'s row is gone.
fn runs_to_its_end(handle: i64) -> bool {
    (0..ROUND_BUDGET).any(|_| {
        run_one_round();
        with_tasks(|table| table.get(&handle).is_none()).unwrap_or(true)
    })
}

/// Wait on `handle` and check what it left: the result, and no row.
fn passes(handle: i64) {
    // SAFETY: `handle` names a live coroutine of this thread.
    let result = unsafe { axle_coro_await(handle) };
    assert_eq!(result, PASSED);
    let gone = with_tasks(|table| table.get(&handle).is_none()).unwrap_or(true);
    assert!(gone, "a consumed coroutine leaves no row");
}

/// Collapse a primitive's answer into the look's: closed counts as an answer.
fn answered<T>(poll: Poll<T>) -> Poll<()> {
    match poll {
        Poll::Ready(_) => Poll::Ready(()),
        Poll::Pending => Poll::Pending,
    }
}

static SEMAPHORE: TaskSemaphore = TaskSemaphore::new(0);

#[test]
fn test_poll_acquire_parks_a_coroutine_until_a_permit_is_released() {
    let handle = machine_on(|| answered(SEMAPHORE.poll_acquire()));
    assert!(parked_on_a_wait_list(handle));
    SEMAPHORE.release();
    passes(handle);
    assert_eq!(SEMAPHORE.available(), 0, "the machine took the permit");
}

static LATCH: TaskLatch = TaskLatch::new(1);

/// A machine waiting on a latch is given up by a cancel, and the count-down
/// still brings it to its end.
#[test]
fn test_poll_wait_on_a_latch_is_abandoned_by_a_cancel_and_runs_on() {
    let handle = machine_on(|| answered(LATCH.poll_wait()));
    assert!(parked_on_a_wait_list(handle));
    assert_eq!(LATCH.registered_waiters(), 1);
    // SAFETY: `handle` names a coroutine of this thread at rest.
    unsafe { axle_coro_cancel(handle) };
    LATCH.count_down();
    assert!(
        runs_to_its_end(handle),
        "the abandoned machine runs to its end"
    );
    assert_eq!(LATCH.registered_waiters(), 0);
}

static LOCK: TaskLock = TaskLock::new();

/// The look of a machine that takes [`LOCK`] and lets go at once, from its
/// own resume, so the hold is the coroutine's.
fn takes_and_releases_the_lock() -> Poll<()> {
    match LOCK.poll_lock() {
        Poll::Ready(Ok(())) => {
            assert!(LOCK.unlock().is_ok(), "the coroutine holds what it took");
            Poll::Ready(())
        }
        Poll::Ready(Err(_)) => Poll::Ready(()),
        Poll::Pending => Poll::Pending,
    }
}

#[test]
fn test_poll_lock_parks_a_coroutine_while_the_thread_holds_the_lock() {
    assert!(LOCK.try_lock(), "the test's frame takes the lock first");
    let handle = spawned_machine_on(takes_and_releases_the_lock);
    assert!(
        parked_on_a_wait_list(handle),
        "the coroutine is not the frame"
    );
    assert!(LOCK.unlock().is_ok());
    passes(handle);
    assert!(!LOCK.is_locked());
}

static RW_FOR_WRITE: TaskRwLock = TaskRwLock::new();

fn writes_and_releases() -> Poll<()> {
    match RW_FOR_WRITE.poll_write() {
        Poll::Ready(Ok(())) => {
            assert!(RW_FOR_WRITE.write_unlock().is_ok());
            Poll::Ready(())
        }
        Poll::Ready(Err(_)) => Poll::Ready(()),
        Poll::Pending => Poll::Pending,
    }
}

/// Whether a reader on another thread is let in right now — a holder the
/// writer in line has to stop.
fn a_stranger_reads() -> bool {
    std::thread::spawn(|| {
        let admitted = RW_FOR_WRITE.try_read();
        if admitted {
            assert!(RW_FOR_WRITE.read_unlock().is_ok());
        }
        admitted
    })
    .join()
    .expect("the reading thread does not panic")
}

/// A coroutine waiting for the write side stands in line at every look — once
/// — so a stranger's read is refused until it has had the lock, and admitted
/// after.
#[test]
fn test_poll_write_stands_a_coroutine_in_line_once() {
    assert!(RW_FOR_WRITE.try_read(), "the test's frame reads first");
    let handle = machine_on(writes_and_releases);
    assert!(parked_on_a_wait_list(handle));
    run_one_round();
    assert!(!a_stranger_reads(), "a writer in line stops a new reader");
    assert!(RW_FOR_WRITE.read_unlock().is_ok());
    passes(handle);
    assert!(a_stranger_reads(), "the writer left the line with its hold");
}

static RW_FOR_READ: TaskRwLock = TaskRwLock::new();

fn reads_and_releases() -> Poll<()> {
    match RW_FOR_READ.poll_read() {
        Poll::Ready(Ok(())) => {
            assert!(RW_FOR_READ.read_unlock().is_ok());
            Poll::Ready(())
        }
        Poll::Ready(Err(_)) => Poll::Ready(()),
        Poll::Pending => Poll::Pending,
    }
}

#[test]
fn test_poll_read_parks_a_coroutine_while_a_writer_holds_the_lock() {
    assert!(RW_FOR_READ.try_write(), "the test's frame writes first");
    let handle = machine_on(reads_and_releases);
    assert!(parked_on_a_wait_list(handle));
    assert_eq!(RW_FOR_READ.waiting_readers(), 1);
    assert!(RW_FOR_READ.write_unlock().is_ok());
    passes(handle);
    assert_eq!(RW_FOR_READ.waiting_readers(), 0);
}

static TO_RECEIVE: Channel = Channel::unbounded();

fn receives_the_value() -> Poll<()> {
    match TO_RECEIVE.poll_recv() {
        Poll::Ready(received) => {
            assert_eq!(received, Received::Value(CARRIED));
            Poll::Ready(())
        }
        Poll::Pending => Poll::Pending,
    }
}

#[test]
fn test_poll_recv_parks_a_coroutine_until_a_value_is_sent() {
    let handle = machine_on(receives_the_value);
    assert!(parked_on_a_wait_list(handle));
    assert_eq!(TO_RECEIVE.recv_waiter_count(), 1);
    assert_eq!(TO_RECEIVE.send(CARRIED), SendOutcome::Sent);
    passes(handle);
    assert_eq!(TO_RECEIVE.recv_waiter_count(), 0);
}

static TO_SEND: Channel = Channel::bounded(1);

fn sends_the_value() -> Poll<()> {
    match TO_SEND.poll_send(CARRIED) {
        Poll::Ready(outcome) => {
            assert_eq!(outcome, SendOutcome::Sent);
            Poll::Ready(())
        }
        Poll::Pending => Poll::Pending,
    }
}

/// A send that finds a bounded channel full keeps its value and waits; the
/// receive that makes room wakes it to queue it.
#[test]
fn test_poll_send_parks_a_coroutine_until_a_receive_makes_room() {
    assert_eq!(TO_SEND.send(0), SendOutcome::Sent, "the one slot is taken");
    let handle = machine_on(sends_the_value);
    assert!(parked_on_a_wait_list(handle));
    assert_eq!(TO_SEND.send_waiter_count(), 1);
    assert_eq!(TO_SEND.recv(), Received::Value(0));
    passes(handle);
    assert_eq!(TO_SEND.recv(), Received::Value(CARRIED));
}
