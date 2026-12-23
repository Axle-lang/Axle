//! The coroutine engine's waits reached from a stackful task: a task parks on
//! the handle and its deadline, and the carrier frame below it drives — no wait
//! on a task's stack runs a loop of its own.

use core::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use crate::carrier::{
    axle_await, axle_coro_await, axle_coro_wait_until, axle_task_spawn, run_step,
};
use crate::channel::{Channel, Received, SendAttempt};
use crate::coro::{register_offload, OffloadOutcome};
use crate::coro_scheduler::park_idle;
use crate::marshal::AxleException;
use crate::task::tcb::current_task_handle;
use crate::task_table::TaskEntry;
use crate::thread::with_tasks;

use super::consume::axle_coro_cancel;
use super::{axle_deadline, axle_timer_create};

/// How long a test lets the loop run before it calls a state missing. It bounds
/// a failure, never a passing run.
const GIVE_UP_AFTER: Duration = Duration::from_secs(5);

/// Spawn `entry` on this thread's carrier, with no argument.
fn spawn(entry: extern "C" fn(*mut u8) -> i64) -> i64 {
    // SAFETY: every entry here ignores its argument.
    let handle = unsafe { axle_task_spawn(entry, core::ptr::null_mut()) };
    assert_ne!(handle, 0, "the carrier hosts the task");
    handle
}

/// Await `handle` from this test's own frame, which drives the loop.
fn await_value(handle: i64) -> i64 {
    // SAFETY: `handle` was minted by `spawn` on this thread.
    unsafe { axle_await(handle) }
}

/// Whether `handle`'s task has settled and its result is filed.
fn settled(handle: i64) -> bool {
    with_tasks(|t| matches!(t.get(&handle), Some(TaskEntry::Done { .. }))).unwrap_or(false)
}

/// Run the loop from this frame until `done` answers, counting the steps that
/// advanced nothing and parked the thread.
fn idle_parks_until(done: impl Fn() -> bool) -> usize {
    let started = Instant::now();
    let mut idle_parks = 0;
    while !done() {
        assert!(
            started.elapsed() < GIVE_UP_AFTER,
            "the loop never got there"
        );
        if !run_step() {
            idle_parks += 1;
            park_idle();
        }
    }
    idle_parks
}

/// A task's timeout lands at its own deadline while a task that started after
/// it waits on a longer one.
///
/// A wait that drove a loop on the outer task's stack would run the inner task
/// on top of it, and could not return before the inner wait did: the short
/// deadline would fire at the long one.
#[test]
fn test_a_task_timeout_lands_on_time_while_a_later_task_waits_longer() {
    const SHORT_MS: i64 = 10;
    const LONG_MS: i64 = 600;
    static OUTER_WAITED_MS: AtomicU64 = AtomicU64::new(u64::MAX);

    extern "C" fn outer(_arg: *mut u8) -> i64 {
        let started = Instant::now();
        // SAFETY: a timer minted here and cancelled below, once.
        let ready = unsafe {
            let timer = axle_timer_create(60_000);
            let ready = axle_coro_wait_until(timer, axle_deadline(SHORT_MS));
            axle_coro_cancel(timer);
            ready
        };
        let waited = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
        OUTER_WAITED_MS.store(waited, Ordering::SeqCst);
        i64::from(ready)
    }

    extern "C" fn inner(_arg: *mut u8) -> i64 {
        // SAFETY: as above.
        let ready = unsafe {
            let timer = axle_timer_create(60_000);
            let ready = axle_coro_wait_until(timer, axle_deadline(LONG_MS));
            axle_coro_cancel(timer);
            ready
        };
        i64::from(ready)
    }

    let first = spawn(outer);
    let second = spawn(inner);
    assert_eq!(await_value(first), 0, "the outer wait timed out");
    let waited = OUTER_WAITED_MS.load(Ordering::SeqCst);
    assert!(
        waited < (LONG_MS as u64) / 2,
        "the outer timeout of {SHORT_MS} ms landed after {waited} ms — behind the inner wait"
    );
    assert_eq!(await_value(second), 0, "the inner wait timed out too");
}

/// A `.timeout` on a stackful task waits with a deadline like any future, and
/// giving up stops the wait without stopping the task: it runs on, takes the
/// value sent after the wait gave up, and its outcome is released rather than
/// left as a row nobody will consume.
#[test]
fn test_a_timeout_on_a_task_stops_waiting_and_the_task_runs_on() {
    static CHANNEL: Channel = Channel::unbounded();
    static RECEIVER: AtomicI64 = AtomicI64::new(0);
    static RECEIVED: AtomicI64 = AtomicI64::new(0);

    extern "C" fn receives(_arg: *mut u8) -> i64 {
        let Received::Value(value) = CHANNEL.recv() else {
            return -1;
        };
        RECEIVED.store(value, Ordering::SeqCst);
        value
    }

    extern "C" fn times_out(_arg: *mut u8) -> i64 {
        let receiver = RECEIVER.load(Ordering::SeqCst);
        // SAFETY: `receiver` is a task handle of this thread's carrier.
        if unsafe { axle_coro_wait_until(receiver, axle_deadline(10)) } {
            return -1;
        }
        // SAFETY: as above; the expiry edge's cancel.
        unsafe { axle_coro_cancel(receiver) };
        if CHANNEL.try_send(42) != SendAttempt::Sent {
            return -2;
        }
        1
    }

    let receiver = spawn(receives);
    RECEIVER.store(receiver, Ordering::SeqCst);
    let waiter = spawn(times_out);
    assert_eq!(
        await_value(waiter),
        1,
        "the wait on a task must time out, not refuse"
    );
    idle_parks_until(|| RECEIVED.load(Ordering::SeqCst) != 0);
    assert_eq!(RECEIVED.load(Ordering::SeqCst), 42, "the task ran on");
    assert!(
        with_tasks(|t| t.get(&receiver).is_none()).unwrap_or(false),
        "an abandoned task leaves no row behind"
    );
}

/// A task asleep on a timer is filed back to be woken at the deadline, not
/// re-queued: a sibling that is ready runs at once, with no idle park before it.
#[test]
fn test_a_task_asleep_on_a_timer_does_not_hold_back_a_ready_sibling() {
    extern "C" fn sleeps(_arg: *mut u8) -> i64 {
        // SAFETY: a timer minted here and consumed once by the await.
        unsafe { axle_await(axle_timer_create(30)) }
    }

    extern "C" fn answers(_arg: *mut u8) -> i64 {
        5
    }

    let sleeper = spawn(sleeps);
    let sibling = spawn(answers);
    assert_eq!(
        idle_parks_until(|| settled(sibling)),
        0,
        "the carrier parked idle with a ready task queued behind a sleeping one"
    );
    assert_eq!(await_value(sibling), 5);
    assert_eq!(await_value(sleeper), 0, "the sleeper woke at its deadline");
}

/// A task waiting on an offload is woken by the offload finishing, not
/// re-queued to poll it, on the same terms as the timer above.
#[test]
fn test_a_task_waiting_on_an_offload_does_not_hold_back_a_ready_sibling() {
    static OFFLOAD: AtomicI64 = AtomicI64::new(0);

    extern "C" fn waits(_arg: *mut u8) -> i64 {
        // SAFETY: an offload handle minted on this thread, consumed once.
        unsafe { axle_await(OFFLOAD.load(Ordering::SeqCst)) }
    }

    extern "C" fn answers(_arg: *mut u8) -> i64 {
        5
    }

    OFFLOAD.store(
        register_offload(|| {
            std::thread::sleep(Duration::from_millis(30));
            OffloadOutcome::ok(9)
        }),
        Ordering::SeqCst,
    );
    let waiter = spawn(waits);
    let sibling = spawn(answers);
    assert_eq!(
        idle_parks_until(|| settled(sibling)),
        0,
        "the carrier parked idle with a ready task queued behind a waiting one"
    );
    assert_eq!(await_value(sibling), 5);
    assert_eq!(
        await_value(waiter),
        9,
        "the waiter woke when the offload finished"
    );
}

/// A task waiting for its own handle is refused by name: its block is out of
/// the table because it is the one running, and the wait would never end.
#[test]
fn test_a_task_waiting_for_its_own_handle_is_refused() {
    extern "C" fn awaits_itself(_arg: *mut u8) -> i64 {
        let Some(me) = current_task_handle() else {
            return -1;
        };
        AxleException::reset_last_raised();
        // SAFETY: the running task's own handle; the raise is the answer.
        let value = unsafe { axle_coro_await(me) };
        let named = AxleException::last_raised()
            .is_some_and(|(_, message)| message.contains("its own handle"));
        // SAFETY: a poll followed by the take that clears it.
        unsafe {
            if crate::exception::axle_has_exception() {
                crate::exception::axle_take_exception();
            }
        }
        i64::from(named) * 10 + value
    }

    assert_eq!(
        await_value(spawn(awaits_itself)),
        10,
        "the refusal must name the task's own handle"
    );
}
