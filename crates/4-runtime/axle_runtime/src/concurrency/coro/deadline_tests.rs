//! A machine's wait with a deadline: the guard that yields it, the wakes it is
//! owed, and what is left of them once the wait is over.

use core::{mem, ptr};
use std::time::{Duration, Instant};

use axle_common::abi::{MACHINE_STATE_DONE, MACHINE_STATE_START};

use crate::carrier::{axle_coro_await, axle_coro_wait_until};
use crate::coro_round::{axle_coro_start, run_one_round};
use crate::handle_bind::{mint_handle, HandleOwner};
use crate::os_time::Monotonic;
use crate::resume_cells::{NOT_RESUMING, NO_DEPENDENCY};
use crate::spawn_args::axle_spawn_args_alloc;
use crate::thread::with_tasks;

use super::consume::axle_coro_cancel;
use super::create::{axle_coro_create, axle_coro_is_done_by};
use super::{axle_deadline, axle_timer_create, PARK_DEP, RESUMING};

/// Far enough that no test reaches it.
const NEVER_MS: i64 = 60_000;

/// Soon, and long beside one round of the loop.
const SOON_MS: i64 = 30;

/// Bounds a failure, never a passing run: a machine that missed its deadline
/// would wait for [`NEVER_MS`].
const GIVE_UP_AFTER: Duration = Duration::from_secs(10);

/// The state [`waits_until_a_deadline`] waits in.
const WAITING: i64 = 1;

/// What it answers when its dependency came first, and when time was up.
const ANSWERED: i64 = 7;
const GAVE_UP: i64 = 8;

/// The frame of [`waits_until_a_deadline`], as the compiler lays one out: the
/// state, the awaited handle, the deadline.
#[repr(C)]
struct WaitingFrame {
    state: i64,
    dependency: i64,
    deadline: i64,
}

/// The machine `await f.timeout(ms)` becomes.
extern "C" fn waits_until_a_deadline(frame: *mut u8) -> i64 {
    // SAFETY: the frame [`waiting_machine`] filled, live while it runs.
    let frame = unsafe { &mut *(frame as *mut WaitingFrame) };
    if frame.state == MACHINE_STATE_START {
        frame.state = WAITING;
        return 0;
    }
    // SAFETY: a handle of this thread, given up or consumed once.
    unsafe {
        if !axle_coro_is_done_by(frame.dependency, frame.deadline) {
            return 0;
        }
        frame.state = MACHINE_STATE_DONE;
        if axle_coro_wait_until(frame.dependency, frame.deadline) {
            axle_coro_await(frame.dependency);
            return ANSWERED;
        }
        axle_coro_cancel(frame.dependency);
        GAVE_UP
    }
}

/// A machine waiting on `dependency` for `ms` milliseconds, its first segment
/// run.
fn waiting_machine(dependency: i64, ms: i64) -> i64 {
    let size = mem::size_of::<WaitingFrame>() as i64;
    // SAFETY: a fresh frame of the size the machine reads, owned by the table.
    unsafe {
        let frame = axle_spawn_args_alloc(size);
        (frame as *mut WaitingFrame).write(WaitingFrame {
            state: MACHINE_STATE_START,
            dependency,
            deadline: axle_deadline(ms),
        });
        let machine =
            axle_coro_create(waits_until_a_deadline, frame, size, ptr::null(), 0, 0, None);
        axle_coro_start(machine);
        machine
    }
}

fn timer(ms: i64) -> i64 {
    // SAFETY: a timer has no preconditions.
    unsafe { axle_timer_create(ms) }
}

fn owes_wakes() -> bool {
    with_tasks(|t| t.owes_wakes()).expect("a live thread always has a task table")
}

/// What the guard answers a machine being resumed, and the dependency it leaves
/// for the round to park it on.
fn guard_during_a_resume(handle: i64, deadline: i64) -> (bool, i64) {
    let machine = mint_handle(HandleOwner::current());
    RESUMING.with(|r| r.set(machine));
    PARK_DEP.with(|d| d.set(NO_DEPENDENCY));
    // SAFETY: any words are acceptable input to the guard.
    let over = unsafe { axle_coro_is_done_by(handle, deadline) };
    let dependency = PARK_DEP.with(|d| d.replace(NO_DEPENDENCY));
    RESUMING.with(|r| r.set(NOT_RESUMING));
    (over, dependency)
}

#[test]
fn test_deadline_is_past_for_no_time_and_ahead_for_some() {
    let now = Monotonic::now().to_abi();
    // SAFETY: no preconditions.
    let at = |ms| unsafe { axle_deadline(ms) };
    assert!(at(NEVER_MS) > now);
    for past in [0, -1, i64::MIN] {
        assert!(at(past) <= Monotonic::now().to_abi(), "{past} ms is over");
    }
    assert!(at(i64::MAX) > now, "a huge delay never wraps into the past");
}

#[test]
fn test_guard_yields_on_the_dependency_and_owes_the_deadline() {
    let pending = timer(NEVER_MS);
    // SAFETY: no preconditions.
    let deadline = unsafe { axle_deadline(NEVER_MS) };
    assert_eq!(guard_during_a_resume(pending, deadline), (false, pending));
    assert!(owes_wakes(), "the deadline wakes the machine too");
}

/// A dependency left behind would park the machine, at its next wait, on a
/// handle it had given up.
#[test]
fn test_guard_whose_time_is_up_names_no_dependency() {
    let pending = timer(NEVER_MS);
    assert_eq!(guard_during_a_resume(pending, 0), (true, NO_DEPENDENCY));
    assert!(!owes_wakes());
}

/// The wait that follows the guard looks again, and gives up without naming the
/// dependency either.
#[test]
fn test_wait_until_a_past_deadline_leaves_no_dependency() {
    let pending = timer(NEVER_MS);
    RESUMING.with(|r| r.set(mint_handle(HandleOwner::current())));
    PARK_DEP.with(|d| d.set(NO_DEPENDENCY));
    // SAFETY: a handle of this thread.
    let settled = unsafe { axle_coro_wait_until(pending, 0) };
    RESUMING.with(|r| r.set(NOT_RESUMING));
    assert!(!settled);
    assert_eq!(PARK_DEP.with(|d| d.get()), NO_DEPENDENCY);
}

#[test]
fn test_guard_outside_a_resume_registers_nothing() {
    let pending = timer(NEVER_MS);
    // SAFETY: any words are acceptable input to the guard.
    let over = unsafe { axle_coro_is_done_by(pending, axle_deadline(NEVER_MS)) };
    assert!(!over);
    assert!(!owes_wakes(), "there is no machine to wake");
}

#[test]
fn test_machine_gives_up_at_its_deadline() {
    let started = Instant::now();
    let machine = waiting_machine(timer(NEVER_MS), SOON_MS);
    // SAFETY: the machine just created on this thread.
    assert_eq!(unsafe { axle_coro_await(machine) }, GAVE_UP);
    let waited = started.elapsed();
    assert!(
        waited >= Duration::from_millis(SOON_MS as u64),
        "{waited:?}"
    );
    assert!(waited < GIVE_UP_AFTER, "{waited:?}");
}

#[test]
fn test_machine_takes_an_answer_that_comes_before_its_deadline() {
    let started = Instant::now();
    let machine = waiting_machine(timer(SOON_MS), NEVER_MS);
    // SAFETY: the machine just created on this thread.
    assert_eq!(unsafe { axle_coro_await(machine) }, ANSWERED);
    assert!(started.elapsed() < GIVE_UP_AFTER);
}

/// A server that bounds each read by a long timeout answers most of them early:
/// none may stay filed until its deadline.
#[test]
fn test_answered_waits_leave_no_wake_owed() {
    const TURNS: usize = 50;
    for _ in 0..TURNS {
        let machine = waiting_machine(timer(0), NEVER_MS);
        // SAFETY: the machine just created on this thread.
        assert_eq!(unsafe { axle_coro_await(machine) }, ANSWERED);
    }
    assert!(!owes_wakes());
}

/// Rounds that find nothing new resume nobody: the machine waits for its two
/// wakes, and is there for the one that comes.
#[test]
fn test_rounds_before_the_deadline_leave_the_machine_parked() {
    const ROUNDS: usize = 32;
    let machine = waiting_machine(timer(NEVER_MS), NEVER_MS);
    run_one_round();
    for _ in 0..ROUNDS {
        assert!(!run_one_round(), "nothing moved");
    }
    // SAFETY: the machine just created on this thread, given up.
    unsafe { axle_coro_cancel(machine) };
}
