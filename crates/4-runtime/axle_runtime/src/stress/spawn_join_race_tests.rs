//! Concurrency fixture: the OS-thread spawn / join pair, repeated and driven
//! from several threads at once.
//!
//! # Invariant it holds
//!
//! Each spawn mints a handle no other spawn has ever used, files its worker
//! under that handle in the *spawning* thread's table, and each join returns
//! the result of the worker that handle names — exactly once, for every cycle.
//!
//! # The failure it catches
//!
//! - a handle sequence that is not process-global, so two threads mint the same
//!   value: one thread's join then resolves the other's worker, and the value
//!   that comes back is a stranger's;
//! - a table that loses a filing, or a consume that takes the row before the
//!   result is in it: the join answers a value the body never returned, or the
//!   result of the previous cycle.
//!
//! Both are silent in production — the program gets a plausible integer — which
//! is why the body returns the value it was handed, and why the value is
//! derived from the cycle index rather than a constant.
//!
//! `#[ignore]`d for the reason the stress module header gives: every cycle
//! creates and destroys a real OS thread.

use std::collections::HashSet;
use std::thread;

use crate::thread::{axle_thread_await, axle_thread_spawn};

/// Sequential cycles in the single-threaded case.
const CYCLES: i64 = 128;

/// Threads joining concurrently in the contended case.
const WORKERS: usize = 8;

/// Cycles each of those threads runs.
const PER_WORKER: i64 = 32;

/// Answer the value that was handed to the body, read out of the argument.
///
/// The argument is the value itself and never a pointer, so the fixture needs
/// no allocation to carry a result and has nothing to free on the way out.
extern "C" fn echo_value_of_arg(arg: *mut u8) -> i64 {
    arg as i64
}

/// Spawn one worker carrying `value` and join it, answering `(handle, result)`.
///
/// A non-zero `value` is the only requirement: the entry reads the number back
/// out of the argument and dereferences nothing.
fn spawn_and_join(value: i64) -> (i64, i64) {
    assert_ne!(
        value, 0,
        "the argument is the value, and 0 is never a value here"
    );
    // SAFETY: `echo_value_of_arg` only reads the number back out of the
    // pointer, so any non-zero value is a valid argument for it.
    let handle = unsafe { axle_thread_spawn(echo_value_of_arg, value as *mut u8, None) };
    assert_ne!(
        handle, 0,
        "the platform refused the spawn for value {value}"
    );
    // SAFETY: `handle` was minted by `axle_thread_spawn` on this thread and has
    // not been consumed by anything else.
    let result = unsafe { axle_thread_await(handle) };
    (handle, result)
}

/// Every cycle answers the value its own body was given, and no handle repeats.
#[test]
#[ignore = "creates a real OS thread per cycle; run with --ignored"]
fn test_every_spawn_join_cycle_answers_the_value_its_own_body_was_given() {
    let mut handles = Vec::new();
    for cycle in 1..=CYCLES {
        let (handle, result) = spawn_and_join(cycle);
        assert_eq!(
            result, cycle,
            "cycle {cycle}: the join answered {result}, which is another body's value"
        );
        handles.push(handle);
    }

    let distinct: HashSet<i64> = handles.iter().copied().collect();
    assert_eq!(
        distinct.len(),
        CYCLES as usize,
        "{CYCLES} cycles minted only {} distinct handles: the sequence is not global",
        distinct.len()
    );
}

/// Concurrently, every handle is still minted once and every result still
/// belongs to its own cycle.
#[test]
#[ignore = "creates a real OS thread per cycle; run with --ignored"]
fn test_concurrent_spawn_join_mints_each_handle_once_and_answers_each_result() {
    let workers: Vec<_> = (0..WORKERS)
        .map(|worker| {
            thread::spawn(move || {
                let base = 1 + worker as i64 * PER_WORKER;
                let mut handles = Vec::new();
                for offset in 0..PER_WORKER {
                    let value = base + offset;
                    let (handle, result) = spawn_and_join(value);
                    assert_eq!(
                        result, value,
                        "worker {worker}: the join answered {result}, not {value}"
                    );
                    handles.push(handle);
                }
                handles
            })
        })
        .collect();

    let mut all = Vec::new();
    for worker in workers {
        all.extend(worker.join().expect("a spawn/join worker"));
    }

    assert_eq!(
        all.len(),
        WORKERS * PER_WORKER as usize,
        "not every cycle ran, so this proves nothing"
    );
    let distinct: HashSet<i64> = all.iter().copied().collect();
    assert_eq!(
        distinct.len(),
        all.len(),
        "two spawns across threads minted the same handle, so a join names a stranger's body"
    );
}
