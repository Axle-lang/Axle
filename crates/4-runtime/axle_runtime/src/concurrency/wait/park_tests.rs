//! A coroutine waiting on a primitive through [`poll_or_park`]: registered and
//! yielded at its first look, woken by the release, taken off the list by the
//! resume that finds the primitive ready — and a coroutine holding one, which a
//! cancel gives up on rather than tears down.
//!
//! The primitive here is a gate — open or shut — so the tests exercise the
//! engine and the round's filing, not one primitive's predicate.

use core::ptr;
use core::time::Duration;

use axle_common::abi::{ASYNC_STATE_DONE, ASYNC_STATE_START};

use crate::carrier::axle_coro_await;
use crate::coro::axle_coro_is_done;
use crate::coro::consume::axle_coro_cancel;
use crate::coro::create::axle_coro_create;
use crate::coro::types::Listing;
use crate::coro_round::{axle_coro_start, run_one_round};
use crate::resume_cells::RESUMING;
use crate::spawn_args::axle_spawn_args_alloc;
use crate::sync::Mutex;
use crate::task_table::TaskEntry;
use crate::thread::with_tasks;

use super::list::{self, WaitList};
use super::{coroutine_holds_a_primitive, poll_or_park, Poll, TaskLock};

/// What a machine that passed its gate returns.
const PASSED: i64 = 5;
/// The state word of a machine parked at its gate.
const AT_GATE: i64 = 1;
/// The frame word carrying the gate's address.
const GATE_WORD: usize = 1;
/// The frame size, in words: the state, then the gate.
const FRAME_WORDS: usize = 2;
/// How long the releasing thread lets the waiter's thread idle first.
const RELEASE_DELAY: Duration = Duration::from_millis(20);
/// The rounds a test drives before it calls a machine lost.
const ROUND_BUDGET: usize = 16;

/// A primitive with one bit of state: a waiter passes once it is open.
struct Gate {
    open: bool,
    waiters: WaitList,
}

impl Gate {
    const fn shut() -> Mutex<Gate> {
        Mutex::new(Gate {
            open: false,
            waiters: WaitList::new(),
        })
    }

    fn waiters(&mut self) -> &mut WaitList {
        &mut self.waiters
    }

    fn passable(&mut self) -> Poll<()> {
        match self.open {
            true => Poll::Ready(()),
            false => Poll::Pending,
        }
    }
}

/// Open `gate` and wake its longest waiter, as a release does: the wake is
/// sent with the primitive's lock released.
fn open(gate: &Mutex<Gate>) {
    let woken = {
        let mut state = gate.lock();
        state.open = true;
        state.waiters.pop()
    };
    list::wake(woken);
}

fn registered(gate: &Mutex<Gate>) -> usize {
    gate.lock().waiters.len()
}

/// The gate a machine's frame names.
///
/// # Safety
///
/// `frame` is a frame built by [`machine_at`], whose gate is a `static`.
unsafe fn gate_of(frame: *mut u8) -> &'static Mutex<Gate> {
    // SAFETY: word `GATE_WORD` holds the address of a `static` gate.
    unsafe { &*(*(frame as *const i64).add(GATE_WORD) as *const Mutex<Gate>) }
}

/// A machine that waits at its gate and then finishes.
extern "C" fn waits_at_gate(frame: *mut u8) -> i64 {
    // SAFETY: the round hands back the frame `machine_at` built.
    let gate = unsafe { gate_of(frame) };
    pass_or_yield(frame, gate)
}

/// A machine whose first resume registers at its gate, then opens it and
/// drives a nested round before it yields — a release landing while it runs,
/// and the drain of an inline await that would throw its wake away.
extern "C" fn opens_its_gate_while_running(frame: *mut u8) -> i64 {
    // SAFETY: the round hands back the frame `machine_at` built.
    let gate = unsafe { gate_of(frame) };
    // SAFETY: word 0 of the frame is the state word.
    let first = unsafe { *(frame as *const i64) } == ASYNC_STATE_START;
    let answer = pass_or_yield(frame, gate);
    if first {
        open(gate);
        run_one_round();
    }
    answer
}

/// A machine whose first resume registers at its gate and then has its own
/// handle cancelled — a cancel landing while the round holds it.
extern "C" fn cancelled_while_at_gate(frame: *mut u8) -> i64 {
    // SAFETY: the round hands back the frame `machine_at` built.
    let gate = unsafe { gate_of(frame) };
    // SAFETY: word 0 of the frame is the state word.
    let first = unsafe { *(frame as *const i64) } == ASYNC_STATE_START;
    let answer = pass_or_yield(frame, gate);
    if first {
        let own = RESUMING.with(|resuming| resuming.get());
        // SAFETY: the handle names this thread's running coroutine.
        unsafe { axle_coro_cancel(own) };
    }
    answer
}

/// The lock [`holds_then_lets_go`] takes.
static HELD: TaskLock = TaskLock::new();

/// A machine that takes [`HELD`] without waiting and yields holding it, then
/// lets go and finishes.
extern "C" fn holds_then_lets_go(frame: *mut u8) -> i64 {
    let state = frame as *mut i64;
    // SAFETY: word 0 of the frame is the state word.
    match unsafe { *state } {
        ASYNC_STATE_START => {
            assert!(HELD.try_lock(), "the lock is free for the first resume");
            // SAFETY: as above.
            unsafe { *state = AT_GATE };
            0
        }
        _ => {
            assert!(HELD.unlock().is_ok(), "the holder lets go of its own lock");
            // SAFETY: as above.
            unsafe { *state = ASYNC_STATE_DONE };
            PASSED
        }
    }
}

/// The lock [`finishes_holding`] takes and never lets go of.
static KEPT: TaskLock = TaskLock::new();

/// A machine that takes [`KEPT`] and finishes still holding it.
extern "C" fn finishes_holding(frame: *mut u8) -> i64 {
    assert!(KEPT.try_lock(), "the lock is free for the one resume");
    // SAFETY: word 0 of the frame is the state word.
    unsafe { *(frame as *mut i64) = ASYNC_STATE_DONE };
    PASSED
}

fn pass_or_yield(frame: *mut u8, gate: &Mutex<Gate>) -> i64 {
    let state = frame as *mut i64;
    match poll_or_park(gate, Gate::waiters, Gate::passable) {
        Poll::Ready(()) => {
            // SAFETY: word 0 of the frame is the state word.
            unsafe { *state = ASYNC_STATE_DONE };
            PASSED
        }
        Poll::Pending => {
            // SAFETY: as above.
            unsafe { *state = AT_GATE };
            0
        }
    }
}

/// A registered, unstarted coroutine running `resume` against `gate`.
fn machine_at(resume: extern "C" fn(*mut u8) -> i64, gate: &'static Mutex<Gate>) -> i64 {
    let frame_bytes = (FRAME_WORDS * core::mem::size_of::<i64>()) as i64;
    // SAFETY: a fresh frame of the size the machine reads, handed to the
    // table, which owns and frees it.
    unsafe {
        let frame = axle_spawn_args_alloc(frame_bytes);
        *(frame as *mut i64) = ASYNC_STATE_START;
        *(frame as *mut i64).add(GATE_WORD) = gate as *const Mutex<Gate> as i64;
        axle_coro_create(resume, frame, frame_bytes, ptr::null(), 0, 0, None)
    }
}

fn parked_on_a_wait_list(handle: i64) -> bool {
    with_tasks(|table| match table.get(&handle) {
        Some(TaskEntry::Coro(c)) => matches!(c.listing, Listing::Listed { .. }),
        _ => false,
    })
    .unwrap_or(false)
}

/// A machine refused by its first look is registered on the list and filed as
/// parked there — not re-queued, which would resume it every round — and the
/// release's wake brings it back to pass.
#[test]
fn test_poll_or_park_parks_a_coroutine_until_the_release_wakes_it() {
    static GATE: Mutex<Gate> = Gate::shut();
    let handle = machine_at(waits_at_gate, &GATE);
    // SAFETY: `handle` was just returned by `axle_coro_create` on this thread.
    unsafe { axle_coro_start(handle) };
    assert_eq!(registered(&GATE), 1, "the refused machine is registered");
    assert!(
        parked_on_a_wait_list(handle),
        "the machine is filed parked on the list, not runnable"
    );

    open(&GATE);
    // SAFETY: `handle` names a live coroutine of this thread.
    let result = unsafe { axle_coro_await(handle) };
    assert_eq!(result, PASSED);
    assert_eq!(registered(&GATE), 0, "the passing resume leaves no entry");
}

/// A wake that reaches a machine while it runs is kept on its row, so a round
/// nested in its resume cannot drain it away, and the machine is made runnable
/// when it is filed.
#[test]
fn test_poll_or_park_keeps_a_wake_that_lands_while_the_machine_runs() {
    static GATE: Mutex<Gate> = Gate::shut();
    let handle = machine_at(opens_its_gate_while_running, &GATE);
    // SAFETY: `handle` was just returned by `axle_coro_create` on this thread.
    unsafe { axle_coro_start(handle) };
    run_one_round();
    // SAFETY: any `i64` is acceptable input to the peek.
    let finished = unsafe { axle_coro_is_done(handle) };
    assert!(
        finished,
        "a machine woken while it ran is runnable: one round finishes it"
    );
    // SAFETY: `handle` names a live coroutine of this thread.
    let result = unsafe { axle_coro_await(handle) };
    assert_eq!(result, PASSED);
}

/// A release on another thread reaches a coroutine parked on a list: the wake
/// is posted to the inbox the registration named, and the waiting thread,
/// counted on that inbox, idles there until it lands.
#[test]
fn test_poll_or_park_is_woken_by_a_release_on_another_thread() {
    static GATE: Mutex<Gate> = Gate::shut();
    let handle = machine_at(waits_at_gate, &GATE);
    // SAFETY: `handle` was just returned by `axle_coro_create` on this thread.
    unsafe { axle_coro_start(handle) };
    assert!(parked_on_a_wait_list(handle));
    let releaser = std::thread::spawn(|| {
        std::thread::sleep(RELEASE_DELAY);
        open(&GATE);
    });
    // SAFETY: `handle` names a live coroutine of this thread.
    let result = unsafe { axle_coro_await(handle) };
    releaser
        .join()
        .expect("the releasing thread does not panic");
    assert_eq!(result, PASSED);
    assert_eq!(registered(&GATE), 0);
}

/// A cancel that lands while the round holds a machine parked on a list gives
/// it up as well: the settle files the park and abandons the row.
#[test]
fn test_cancel_while_running_abandons_a_coroutine_that_parked_on_a_wait_list() {
    static GATE: Mutex<Gate> = Gate::shut();
    let handle = machine_at(cancelled_while_at_gate, &GATE);
    // SAFETY: `handle` was just returned by `axle_coro_create` on this thread.
    unsafe { axle_coro_start(handle) };
    let (consumed, kept) =
        with_tasks(|table| (table.row(handle).is_none(), table.get(&handle).is_some()))
            .unwrap_or((false, false));
    assert!(consumed, "an abandoned handle reads as consumed");
    assert!(kept, "the row stays for the run to its end");
    assert_eq!(registered(&GATE), 1);

    open(&GATE);
    let finished = (0..ROUND_BUDGET).any(|_| {
        run_one_round();
        with_tasks(|table| table.get(&handle).is_none()).unwrap_or(true)
    });
    assert!(finished, "the abandoned machine runs to its end");
}

/// A cancel on a coroutine that holds a lock gives it up: torn down, it would
/// leave the lock held by nobody alive. It runs on to its release.
#[test]
fn test_cancel_abandons_a_coroutine_that_holds_a_lock() {
    static UNUSED: Mutex<Gate> = Gate::shut();
    let handle = machine_at(holds_then_lets_go, &UNUSED);
    // SAFETY: `handle` was just returned by `axle_coro_create` on this thread.
    unsafe { axle_coro_start(handle) };
    assert!(coroutine_holds_a_primitive(handle));
    // SAFETY: `handle` names a coroutine of this thread at rest.
    unsafe { axle_coro_cancel(handle) };
    let kept = with_tasks(|table| table.get(&handle).is_some()).unwrap_or(false);
    assert!(kept, "a holder is abandoned, not torn down");

    let finished = (0..ROUND_BUDGET).any(|_| {
        run_one_round();
        with_tasks(|table| table.get(&handle).is_none()).unwrap_or(true)
    });
    assert!(finished, "the abandoned holder runs to its end");
    assert!(!HELD.is_locked(), "and lets go of its lock");
    assert!(!coroutine_holds_a_primitive(handle));
}

/// A machine that ends holding a lock leaves no count behind: the count would
/// outlive its handle, and a later machine under the same handle would read as
/// a holder.
#[test]
fn test_a_coroutine_that_finishes_holding_a_lock_leaves_no_count() {
    static UNUSED: Mutex<Gate> = Gate::shut();
    let handle = machine_at(finishes_holding, &UNUSED);
    // SAFETY: `handle` was just returned by `axle_coro_create` on this thread.
    unsafe { axle_coro_start(handle) };
    let done = with_tasks(|table| matches!(table.get(&handle), Some(TaskEntry::Done { .. })))
        .unwrap_or(false);
    assert!(done, "the machine finished in its first segment");
    assert!(!coroutine_holds_a_primitive(handle));
}

/// A frame that is no coroutine's resume waits in place: the door answers
/// ready and registers nothing.
#[test]
fn test_poll_or_park_outside_a_coroutine_waits_in_place() {
    static GATE: Mutex<Gate> = Gate::shut();
    GATE.lock().open = true;
    let answer = poll_or_park(&GATE, Gate::waiters, Gate::passable);
    assert!(matches!(answer, Poll::Ready(())));
    assert_eq!(registered(&GATE), 0);
}

/// A cancel on a machine parked on a wait list abandons it: the handle reads as
/// consumed, the registration stays for the release, and the machine runs to
/// its end and leaves no row.
#[test]
fn test_cancel_abandons_a_coroutine_parked_on_a_wait_list() {
    static GATE: Mutex<Gate> = Gate::shut();
    let handle = machine_at(waits_at_gate, &GATE);
    // SAFETY: `handle` was just returned by `axle_coro_create` on this thread.
    unsafe {
        axle_coro_start(handle);
        axle_coro_cancel(handle);
    }
    let (consumed, kept) =
        with_tasks(|table| (table.row(handle).is_none(), table.get(&handle).is_some()))
            .unwrap_or((false, false));
    assert!(consumed, "an abandoned handle reads as consumed");
    assert!(kept, "the row stays for the run to its end");
    assert_eq!(
        registered(&GATE),
        1,
        "the registration is not torn off the list"
    );

    open(&GATE);
    let finished = (0..ROUND_BUDGET).any(|_| {
        run_one_round();
        with_tasks(|table| table.get(&handle).is_none()).unwrap_or(true)
    });
    assert!(finished, "the abandoned machine runs to its end");
    assert_eq!(registered(&GATE), 0);
}
