//! One blocking call, waited on by a frame with a stack and by a machine: same
//! value, same raise, and a `finish` that runs once or not at all.

use alloc::rc::Rc;
use alloc::string::String;
use alloc::sync::Arc;
use core::cell::Cell;
use core::ffi::{c_char, CStr};
use core::sync::atomic::{AtomicBool, Ordering};
use core::time::Duration;
use std::thread;
use std::time::Instant;

use crate::carrier::settle_round;
use crate::coro::consume::{axle_coro_cancel, try_consume, Consume};
use crate::coro::{is_settled, FutureWord, ResultDrop, PARK_DEP, RESUMING};
use crate::exception::{axle_has_exception, take_pending_exception_pair, throw_native_str};
use crate::marshal::{axle_string_free, AxleString};
use crate::resume_cells::NO_DEPENDENCY;
use crate::task_table::TaskEntry;
use crate::thread::with_tasks;

use super::call::BlockingCall;

const DRIVE_BUDGET: Duration = Duration::from_secs(5);
/// Long enough that a machine's first look comes before the worker's answer.
const SLOW: Duration = Duration::from_millis(30);
const MACHINE: i64 = 7_001;
const RAISED_CLASS: &str = "IOException";
const RAISED_MESSAGE: &str = "the call failed";

fn look_as_a_machine(future: i64) -> (bool, i64) {
    let outer = RESUMING.with(|resuming| resuming.replace(MACHINE));
    let before = PARK_DEP.with(|dependency| dependency.replace(NO_DEPENDENCY));
    let settled = is_settled(future);
    let waits_on = PARK_DEP.with(|dependency| dependency.replace(before));
    RESUMING.with(|resuming| resuming.set(outer));
    (settled, waits_on)
}

/// Look as a machine until the wait ends, turning the carrier in between.
fn awaited(future: i64) -> Option<i64> {
    let deadline = Instant::now() + DRIVE_BUDGET;
    while Instant::now() < deadline {
        if look_as_a_machine(future).0 {
            return match try_consume(future) {
                Consume::Value(value) => Some(value),
                _ => None,
            };
        }
        settle_round();
    }
    None
}

fn rows() -> usize {
    with_tasks(|table| table.values().count()).unwrap_or(0)
}

fn raise() {
    // SAFETY: arms this worker's own exception slot.
    unsafe { throw_native_str(RAISED_CLASS, RAISED_MESSAGE) };
}

fn armed_raise() -> Option<(String, String)> {
    // SAFETY: takes this thread's own exception slot.
    unsafe { take_pending_exception_pair() }
}

/// Every result a native has, through both doors.
#[test]
fn test_blocking_call_answers_the_same_on_a_stack_and_in_a_machine() {
    fn both<R: FutureWord + 'static>(answer: fn(i32) -> R, word: i64) {
        for nap in [Duration::ZERO, SLOW] {
            let call = || BlockingCall {
                work: move || {
                    thread::sleep(nap);
                    20
                },
                finish: move |n: Option<i32>| answer(n.unwrap_or(-1) + 1),
            };
            assert_eq!(call().wait().into_word(), word);
            assert_eq!(awaited(call().future()), Some(word));
        }
    }
    both(|n| n, 21);
    both(i64::from, 21);
    both(|n| n == 21, 1);
    both(|n| n == 20, 0);
    both(|_| (), 0);
    assert_eq!(rows(), 0, "neither door leaves a row");
}

#[test]
fn test_blocking_call_carries_a_string_through_the_word() {
    let call = BlockingCall {
        work: || String::from("answer"),
        finish: |text: Option<String>| AxleString::from_rust(text.unwrap_or_default()),
    };
    let word = awaited(call.future()).expect("the call answers");
    let text = word as *mut c_char;
    // SAFETY: the word is the NUL-terminated string this future settled with,
    // owned here and freed once, after the last read.
    unsafe {
        assert_eq!(CStr::from_ptr(text).to_str(), Ok("answer"));
        axle_string_free(text);
    }
}

/// A string the worker answered and nobody takes still knows its release.
#[test]
fn test_blocking_call_given_up_after_its_answer_owes_the_string() {
    let call = BlockingCall {
        work: || String::from("answer"),
        finish: |text: Option<String>| AxleString::from_rust(text.unwrap_or_default()),
    };
    let future = call.future();
    let deadline = Instant::now() + DRIVE_BUDGET;
    while !look_as_a_machine(future).0 {
        assert!(Instant::now() < deadline, "the worker never answered");
        settle_round();
    }
    let owes_a_string = with_tasks(|table| {
        matches!(
            table.get(&future),
            Some(TaskEntry::Done {
                result_drop: ResultDrop::String,
                ..
            })
        )
    });
    // SAFETY: a cancel reads this thread's table and accepts any handle.
    unsafe { axle_coro_cancel(future) };
    assert_eq!(owes_a_string, Some(true));
    assert_eq!(rows(), 0);
}

/// The first look names the hand-off the worker's answer wakes, never the wait
/// itself, which nothing would settle.
#[test]
fn test_blocking_call_future_waits_on_the_worker() {
    let future = BlockingCall {
        work: || thread::sleep(SLOW),
        finish: |_: Option<()>| (),
    }
    .future();
    let (settled, waits_on) = look_as_a_machine(future);
    assert!(!settled);
    assert_ne!(waits_on, NO_DEPENDENCY);
    assert_ne!(waits_on, future);
    assert_eq!(awaited(future), Some(0));
}

/// A raise reaches the `finish` as no value, with the pair armed on the
/// caller's thread for the poll that follows.
#[test]
fn test_blocking_call_that_raised_finishes_with_none_and_an_armed_pair() {
    let raises = || BlockingCall {
        work: raise,
        finish: |answered: Option<()>| {
            // SAFETY: reads this thread's own exception slot.
            assert!(answered.is_none() && unsafe { axle_has_exception() });
        },
    };
    let expected = Some((String::from(RAISED_CLASS), String::from(RAISED_MESSAGE)));

    raises().wait();
    assert_eq!(armed_raise(), expected);

    awaited(raises().future());
    assert_eq!(armed_raise(), expected);
    assert_eq!(rows(), 0);
}

/// Given up before, during or after the work, the call runs no `finish` and
/// leaves no row; what the `finish` holds is released once.
#[test]
fn test_blocking_call_given_up_runs_no_finish_and_leaves_no_row() {
    for looks in 0..3 {
        for nap in [Duration::ZERO, SLOW] {
            let finished = Rc::new(Cell::new(false));
            let held = Rc::clone(&finished);
            let over = Arc::new(AtomicBool::new(false));
            let worker = Arc::clone(&over);
            let future = BlockingCall {
                work: move || {
                    thread::sleep(nap);
                    worker.store(true, Ordering::Release);
                },
                finish: move |_: Option<()>| held.set(true),
            }
            .future();
            let settled = (0..looks).any(|_| look_as_a_machine(future).0);
            // SAFETY: the future was minted above on this thread.
            unsafe { axle_coro_cancel(future) };

            assert_eq!(finished.get(), settled, "{looks} looks, {nap:?}");
            assert_eq!(Rc::strong_count(&finished), 1);
            while !over.load(Ordering::Acquire) {
                thread::yield_now();
            }
            settle_round();
            assert_eq!(rows(), 0);
        }
    }
}

/// A frame that is no machine's resume waits in place, on the first look.
#[test]
fn test_blocking_call_future_awaited_by_a_plain_frame_waits_in_place() {
    let future = BlockingCall {
        work: || {
            thread::sleep(SLOW);
            5
        },
        finish: |n: Option<i32>| n.unwrap_or(0),
    }
    .future();
    assert!(is_settled(future));
    assert!(matches!(try_consume(future), Consume::Value(5)));
}
