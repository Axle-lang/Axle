//! A spawned state machine through the real launch door: run by a peer, taken
//! back by its awaiter, parked and resumed, given up on, and what each way out
//! releases.

use core::ptr;
use core::sync::atomic::{AtomicI64, AtomicU64, AtomicUsize, Ordering};
use std::time::Instant;

use axle_common::abi::{MACHINE_STATE_DONE, MACHINE_STATE_START, SLOT_DROP_OWNED};

use crate::coro::consume::axle_coro_cancel;
use crate::coro::types::{CoroFrame, HandedArguments, ResultDrop};
use crate::coro::{axle_coro_is_done, axle_timer_create};
use crate::handle_bind::{mint_handle, HandleOwner};
use crate::injector::{SendFrame, SendTask};
use crate::marshal::AxleException;
use crate::spawn_args::axle_spawn_args_alloc;

use super::tests::{wait_until, PEER_DEADLINE};
use super::*;

/// The state a two-segment machine is in while it waits.
const WAITING: i64 = 1;

/// Words of a machine that parks: its state, then the handle it waits on.
const PARKING_WORDS: i64 = 2;

const WORD_BYTES: i64 = size_of::<i64>() as i64;

/// Milliseconds a parking machine sleeps: long enough that its first segment
/// has returned before the timer is due.
const PAUSE_MS: i64 = 20;

/// What `count_reclaim` is handed, standing for an argument block.
const HANDED_BLOCK: *mut u8 = ptr::without_provenance_mut(0x5a5a_0000);

type Resume = extern "C" fn(*mut u8) -> i64;
type Release = extern "C" fn(*mut u8);

/// What a launch under test passes beside its machine.
#[derive(Default)]
struct Owed {
    /// The destructor of an owned result.
    result: Option<Release>,
    /// The function releasing the handed arguments.
    arguments: Option<Release>,
}

fn started_frame(words: i64) -> *mut u8 {
    // SAFETY: a fresh block of `words` words, whose word 0 is the state.
    unsafe {
        let frame = axle_spawn_args_alloc(words * WORD_BYTES);
        *(frame as *mut i64) = MACHINE_STATE_START;
        frame
    }
}

fn launch(resume: Resume, words: i64, owed: Owed) -> i64 {
    let kind = match owed.result {
        Some(_) => SLOT_DROP_OWNED,
        None => 0,
    };
    let block = match owed.arguments {
        Some(_) => HANDED_BLOCK,
        None => ptr::null_mut(),
    };
    // SAFETY: a fresh frame of the size the machine reads, with no owned slot.
    unsafe {
        axle_coro_launch(
            resume,
            started_frame(words),
            words * WORD_BYTES,
            ptr::null(),
            0,
            kind,
            owed.result,
            block,
            owed.arguments,
        )
    }
}

/// Finish the machine over `frame` with `result`.
fn finish(frame: *mut u8, result: i64) -> i64 {
    // SAFETY: word 0 of the frame is the state field.
    unsafe { *(frame as *mut i64) = MACHINE_STATE_DONE };
    result
}

/// Sleep across one suspension; `None` while the machine must yield.
fn paused(frame: *mut u8) -> Option<()> {
    let words = frame as *mut i64;
    // SAFETY: a parking frame has `PARKING_WORDS` words, and the timer handle
    // belongs to the thread that resumes the machine.
    unsafe {
        if *words == MACHINE_STATE_START {
            *words.add(1) = axle_timer_create(PAUSE_MS);
            *words = WAITING;
        }
        if !axle_coro_is_done(*words.add(1)) {
            return None;
        }
        axle_coro_await(*words.add(1));
    }
    Some(())
}

/// Drive this thread's loop until `ready` answers, within the deadline.
fn drive_to(ready: impl Fn() -> bool) -> bool {
    let start = Instant::now();
    while !ready() {
        if start.elapsed() >= PEER_DEADLINE {
            return false;
        }
        run_step();
    }
    true
}

/// A launch runs none of the body on the launching stack, unlike a call: the
/// machine waits for the loop, as a task with a stack does.
#[test]
fn test_a_launched_machine_runs_only_when_the_loop_does() {
    static RUNS: AtomicUsize = AtomicUsize::new(0);
    extern "C" fn counts(frame: *mut u8) -> i64 {
        RUNS.fetch_add(1, Ordering::SeqCst);
        finish(frame, 5)
    }

    let handle = launch(counts, 1, Owed::default());
    assert_ne!(handle, 0, "the launch files the machine");
    assert_eq!(RUNS.load(Ordering::SeqCst), 0, "the launch ran the body");
    // SAFETY: a handle this thread minted.
    assert_eq!(unsafe { axle_await(handle) }, 5);
    assert_eq!(RUNS.load(Ordering::SeqCst), 1);
}

/// A machine a peer runs parks there, is resumed there, and its result is filed
/// in the table of the thread that launched it.
#[test]
fn test_a_launched_machine_parks_on_a_peer_and_its_result_comes_home() {
    static RAN_ON: AtomicU64 = AtomicU64::new(0);
    extern "C" fn sleeps_then_answers(frame: *mut u8) -> i64 {
        RAN_ON.store(crate::sync::current_tid(), Ordering::SeqCst);
        match paused(frame) {
            Some(()) => finish(frame, 42),
            None => 0,
        }
    }

    let _distributed = crate::carrier_registry::test_override::force(true);
    let handle = launch(sleeps_then_answers, PARKING_WORDS, Owed::default());
    // Not driving this thread's loop: an await that came first would take the
    // machine back and run it here.
    assert!(
        wait_until(|| RAN_ON.load(Ordering::SeqCst) != 0),
        "no peer carrier took the launched machine"
    );
    // SAFETY: a handle this thread minted.
    assert_eq!(unsafe { axle_await(handle) }, 42);
    assert_ne!(
        RAN_ON.load(Ordering::SeqCst),
        crate::sync::current_tid(),
        "the machine was resumed on the thread that launched it"
    );
}

/// An await on a machine no peer has taken takes it back and runs it here.
#[test]
fn test_an_await_takes_back_a_lent_machine_no_peer_has_taken() {
    extern "C" fn answers(frame: *mut u8) -> i64 {
        finish(frame, 31)
    }

    let answer = std::thread::spawn(|| {
        let handle = mint_handle(HandleOwner::current());
        let frame = CoroFrame {
            resume: answers,
            base: started_frame(1),
            size: WORD_BYTES,
            drops: ptr::null(),
            drop_count: 0,
            handed: HandedArguments::NONE,
        };
        // SAFETY: the frame was built above and never resumed.
        let work = unsafe { SendFrame::new(handle, frame, ResultDrop::None) };
        crate::loan::lend(HandleOwner::Unbound, SendTask::Frame(work))
            .expect("this thread's table files the marker");
        // SAFETY: a handle this thread minted.
        let value = unsafe { axle_await(handle) };
        crate::thread_teardown::run();
        value
    })
    .join()
    .expect("the lending thread joins");
    assert_eq!(answer, 31);
}

/// What the launch handed over is released once, when the machine is over and
/// not before: the body still reads it across its suspension.
#[test]
fn test_handed_arguments_are_released_once_the_machine_is_over() {
    static RELEASED: AtomicUsize = AtomicUsize::new(0);
    static SEEN_BY_LAST_SEGMENT: AtomicUsize = AtomicUsize::new(usize::MAX);
    extern "C" fn count_reclaim(block: *mut u8) {
        assert_eq!(block, HANDED_BLOCK);
        RELEASED.fetch_add(1, Ordering::SeqCst);
    }
    extern "C" fn sleeps(frame: *mut u8) -> i64 {
        match paused(frame) {
            Some(()) => {
                SEEN_BY_LAST_SEGMENT.store(RELEASED.load(Ordering::SeqCst), Ordering::SeqCst);
                finish(frame, 9)
            }
            None => 0,
        }
    }

    let owed = Owed {
        arguments: Some(count_reclaim),
        ..Owed::default()
    };
    let handle = launch(sleeps, PARKING_WORDS, owed);
    // SAFETY: a handle this thread minted.
    assert_eq!(unsafe { axle_await(handle) }, 9);
    assert_eq!(
        SEEN_BY_LAST_SEGMENT.load(Ordering::SeqCst),
        0,
        "the arguments were released while the machine still ran"
    );
    assert_eq!(RELEASED.load(Ordering::SeqCst), 1);
}

/// A cancel gives a launched machine up without stopping it: it runs on to its
/// end, and its result and arguments are then released once each.
#[test]
fn test_a_cancelled_launch_runs_to_its_end_and_releases_what_it_owes() {
    static FINISHED: AtomicI64 = AtomicI64::new(0);
    static RESULTS: AtomicUsize = AtomicUsize::new(0);
    static ARGUMENTS: AtomicUsize = AtomicUsize::new(0);
    extern "C" fn count_result(_object: *mut u8) {
        RESULTS.fetch_add(1, Ordering::SeqCst);
    }
    extern "C" fn count_arguments(_block: *mut u8) {
        ARGUMENTS.fetch_add(1, Ordering::SeqCst);
    }
    extern "C" fn sleeps_then_allocates(frame: *mut u8) -> i64 {
        match paused(frame) {
            Some(()) => {
                FINISHED.store(1, Ordering::SeqCst);
                // SAFETY: a plain allocation, which the owned release frees with
                // `libc::free` after the destructor.
                finish(frame, unsafe { libc::malloc(8) } as i64)
            }
            None => 0,
        }
    }

    let owed = Owed {
        result: Some(count_result),
        arguments: Some(count_arguments),
    };
    let handle = launch(sleeps_then_allocates, PARKING_WORDS, owed);
    assert!(run_step(), "the machine runs its first segment");
    // SAFETY: a handle this thread minted, whose machine is parked.
    unsafe { axle_coro_cancel(handle) };
    assert_eq!(
        ARGUMENTS.load(Ordering::SeqCst),
        0,
        "the cancel tore the machine down instead of giving it up"
    );
    assert!(
        drive_to(|| RESULTS.load(Ordering::SeqCst) != 0),
        "the abandoned machine never ran to its end"
    );
    assert_eq!(FINISHED.load(Ordering::SeqCst), 1);
    assert_eq!(RESULTS.load(Ordering::SeqCst), 1);
    assert_eq!(ARGUMENTS.load(Ordering::SeqCst), 1);
}

/// A cancel that lands while the machine runs is settled when it yields, and
/// gives it up all the same.
#[test]
fn test_a_launch_cancelled_while_it_runs_still_reaches_its_end() {
    static HANDLE: AtomicI64 = AtomicI64::new(0);
    static FINISHED: AtomicUsize = AtomicUsize::new(0);
    static ARGUMENTS: AtomicUsize = AtomicUsize::new(0);
    extern "C" fn count_arguments(_block: *mut u8) {
        ARGUMENTS.fetch_add(1, Ordering::SeqCst);
    }
    extern "C" fn cancels_itself_then_sleeps(frame: *mut u8) -> i64 {
        // SAFETY: the handle of the running machine, on the thread that minted it.
        unsafe { axle_coro_cancel(HANDLE.swap(0, Ordering::SeqCst)) };
        match paused(frame) {
            Some(()) => {
                FINISHED.fetch_add(1, Ordering::SeqCst);
                finish(frame, 0)
            }
            None => 0,
        }
    }

    let owed = Owed {
        arguments: Some(count_arguments),
        ..Owed::default()
    };
    HANDLE.store(
        launch(cancels_itself_then_sleeps, PARKING_WORDS, owed),
        Ordering::SeqCst,
    );
    assert!(run_step(), "the machine runs its first segment");
    assert_eq!(
        ARGUMENTS.load(Ordering::SeqCst),
        0,
        "the cancel tore the machine down instead of giving it up"
    );
    assert!(
        drive_to(|| ARGUMENTS.load(Ordering::SeqCst) != 0),
        "the abandoned machine never ran to its end"
    );
    assert_eq!(FINISHED.load(Ordering::SeqCst), 1);
    assert_eq!(ARGUMENTS.load(Ordering::SeqCst), 1);
}

/// A refused launch raises under `spawn` and gives its arguments back: no
/// machine will ever release them.
#[test]
fn test_a_refused_launch_raises_and_gives_the_arguments_back() {
    static RELEASED: AtomicUsize = AtomicUsize::new(0);
    extern "C" fn count_reclaim(_block: *mut u8) {
        RELEASED.fetch_add(1, Ordering::SeqCst);
    }
    extern "C" fn never(_frame: *mut u8) -> i64 {
        0
    }

    AxleException::reset_last_raised();
    // SAFETY: a null frame is what the door refuses; nothing is read from it.
    let handle = unsafe {
        axle_coro_launch(
            never,
            ptr::null_mut(),
            0,
            ptr::null(),
            0,
            0,
            None,
            HANDED_BLOCK,
            Some(count_reclaim),
        )
    };
    assert_eq!(handle, 0);
    assert_eq!(RELEASED.load(Ordering::SeqCst), 1);
    let (_, text) = AxleException::last_raised().expect("the refusal raises");
    assert!(
        text.starts_with("spawn: "),
        "raised under another door: {text}"
    );
}
