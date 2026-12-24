//! The waits, driven by real tasks on one carrier: each primitive is contended
//! by two tasks of the same thread, the case a thread-keyed owner or a
//! thread-blocking wait gets wrong — a sibling walking into a section its owner
//! is parked in, or a carrier frozen on a release only its own task could make.

use core::sync::atomic::{AtomicI64, Ordering};
use core::time::Duration;

use crate::carrier::{axle_await, axle_task_spawn, run_step};
use crate::channel::{Channel, Received, SendAttempt};
use crate::coro::consume::axle_coro_cancel;
use crate::coro::create::axle_coro_create;
use crate::coro::Holder;

use crate::resume_cells::RESUMING;
use crate::spawn_args::axle_spawn_args_alloc;

use super::*;

/// Spawn `entry` with `arg` on this thread's carrier.
fn spawn(entry: extern "C" fn(*mut u8) -> i64, arg: *const u8) -> i64 {
    // SAFETY: every entry here reads only the `'static` it is handed.
    unsafe { axle_task_spawn(entry, arg.cast_mut()) }
}

/// Await `handle` from this test's own frame.
fn await_value(handle: i64) -> i64 {
    // SAFETY: `handle` was minted by `spawn` on this thread.
    unsafe { axle_await(handle) }
}

/// Run the carrier until nothing is runnable.
fn run_until_quiet() {
    while run_step() {}
}

/// Receive from a channel the test owns, answering `-1` if it was closed.
fn park_on(channel: &Channel) -> i64 {
    match channel.recv() {
        Received::Value(value) => value,
        Received::Closed => -1,
    }
}

#[test]
fn test_task_lock_is_reentrant_for_its_owner_and_counts_releases() {
    let lock = TaskLock::new();
    assert_eq!(lock.lock(), Ok(()));
    assert_eq!(lock.lock(), Ok(()));
    assert!(lock.is_held_by_current());
    assert_eq!(lock.unlock(), Ok(()));
    assert!(lock.is_locked(), "one release of two leaves it held");
    assert_eq!(lock.unlock(), Ok(()));
    assert!(!lock.is_locked());
    assert_eq!(lock.unlock(), Err(NotHeld), "a third release is refused");
}

/// A sibling task on the owner's carrier waits, rather than re-entering, while
/// the owner is parked inside; and it takes the lock once the owner releases.
#[test]
fn test_task_lock_excludes_a_sibling_on_the_same_carrier() {
    static LOCK: TaskLock = TaskLock::new();
    static GATE: Channel = Channel::unbounded();
    static SIBLING_IN: AtomicI64 = AtomicI64::new(0);

    extern "C" fn owner(_arg: *mut u8) -> i64 {
        assert_eq!(LOCK.lock(), Ok(()));
        let value = park_on(&GATE);
        let sibling_was_in = SIBLING_IN.load(Ordering::SeqCst);
        let _ = LOCK.unlock();
        value * 10 + sibling_was_in
    }

    extern "C" fn sibling(_arg: *mut u8) -> i64 {
        assert_eq!(LOCK.lock(), Ok(()));
        SIBLING_IN.store(1, Ordering::SeqCst);
        let _ = LOCK.unlock();
        0
    }

    let first = spawn(owner, core::ptr::null());
    assert!(run_step(), "the owner locks and parks");
    let second = spawn(sibling, core::ptr::null());
    assert!(run_step(), "the sibling waits on the lock");
    assert_eq!(SIBLING_IN.load(Ordering::SeqCst), 0);
    assert_eq!(GATE.try_send(4), SendAttempt::Sent);
    assert_eq!(
        await_value(first),
        40,
        "the sibling got in while the owner was still inside"
    );
    assert_eq!(await_value(second), 0);
    assert_eq!(
        SIBLING_IN.load(Ordering::SeqCst),
        1,
        "and got in once released"
    );
    assert!(!LOCK.is_locked());
}

/// A task cannot release a lock another holder took, even one on its own
/// thread.
#[test]
fn test_task_lock_refuses_a_release_by_a_task_that_does_not_hold_it() {
    static LOCK: TaskLock = TaskLock::new();

    extern "C" fn stray(_arg: *mut u8) -> i64 {
        i64::from(LOCK.unlock() == Err(NotHeld))
    }

    assert_eq!(LOCK.lock(), Ok(()));
    assert_eq!(await_value(spawn(stray, core::ptr::null())), 1);
    assert!(
        LOCK.is_held_by_current(),
        "the frame's hold survived the stray release"
    );
    assert_eq!(LOCK.unlock(), Ok(()));
}

/// The frame that holds the lock is not the task that asks for it: `main`
/// awaiting a task that wants the lock `main` holds is a waiting task, not a
/// re-entrance and not a frozen thread.
#[test]
fn test_task_lock_waits_for_a_frame_holder_without_blocking_the_carrier() {
    static LOCK: TaskLock = TaskLock::new();

    extern "C" fn wants_lock(_arg: *mut u8) -> i64 {
        assert_eq!(LOCK.lock(), Ok(()));
        let _ = LOCK.unlock();
        7
    }

    assert_eq!(LOCK.lock(), Ok(()));
    let handle = spawn(wants_lock, core::ptr::null());
    run_until_quiet();
    assert!(
        LOCK.is_held_by_current(),
        "the task did not take a lock the frame holds"
    );
    assert_eq!(LOCK.unlock(), Ok(()));
    assert_eq!(await_value(handle), 7);
}

/// Contending tasks are admitted in the order they parked.
#[test]
fn test_task_lock_admits_waiters_in_arrival_order() {
    static LOCK: TaskLock = TaskLock::new();
    static ORDER: AtomicI64 = AtomicI64::new(0);

    extern "C" fn take_in_turn(arg: *mut u8) -> i64 {
        let digit = arg as i64;
        assert_eq!(LOCK.lock(), Ok(()));
        let prev = ORDER.load(Ordering::SeqCst);
        ORDER.store(prev * 10 + digit, Ordering::SeqCst);
        let _ = LOCK.unlock();
        0
    }

    assert_eq!(LOCK.lock(), Ok(()));
    let handles: Vec<i64> = (1..=3usize)
        .map(|digit: usize| spawn(take_in_turn, digit as *const u8))
        .collect();
    run_until_quiet();
    assert_eq!(LOCK.unlock(), Ok(()));
    for handle in handles {
        assert_eq!(await_value(handle), 0);
    }
    assert_eq!(
        ORDER.load(Ordering::SeqCst),
        123,
        "admitted out of arrival order"
    );
}

/// A semaphore out of permits parks the acquiring task, and the release by a
/// sibling task of the same carrier hands it the permit.
#[test]
fn test_task_semaphore_parks_until_a_sibling_releases() {
    static PERMITS: TaskSemaphore = TaskSemaphore::new(1);
    static GATE: Channel = Channel::unbounded();

    extern "C" fn holder(_arg: *mut u8) -> i64 {
        assert_eq!(PERMITS.acquire(), Ok(()));
        let value = park_on(&GATE);
        PERMITS.release();
        value
    }

    extern "C" fn waiter(_arg: *mut u8) -> i64 {
        assert_eq!(PERMITS.acquire(), Ok(()));
        PERMITS.release();
        5
    }

    let first = spawn(holder, core::ptr::null());
    assert!(run_step());
    let second = spawn(waiter, core::ptr::null());
    run_until_quiet();
    assert_eq!(PERMITS.available(), 0);
    assert!(!PERMITS.try_acquire(), "no permit is left to take");
    assert_eq!(GATE.try_send(3), SendAttempt::Sent);
    assert_eq!(await_value(first), 3);
    assert_eq!(await_value(second), 5);
    assert_eq!(PERMITS.available(), 1, "every permit came back");
}

/// A negative permit count is none, not a debt the first releases pay off.
#[test]
fn test_task_semaphore_reads_a_negative_count_as_none() {
    let permits = TaskSemaphore::new(-4);
    assert_eq!(permits.available(), 0);
    permits.release();
    assert!(permits.try_acquire(), "one release is one permit");
}

/// Reaching zero wakes every waiter at once, and a count-down past zero is a
/// no-op rather than a negative count.
#[test]
fn test_task_latch_wakes_every_waiter_when_it_opens() {
    static LATCH: TaskLatch = TaskLatch::new(2);

    extern "C" fn waits(_arg: *mut u8) -> i64 {
        assert_eq!(LATCH.wait(), Ok(()));
        1
    }

    let handles: Vec<i64> = (0..3).map(|_| spawn(waits, core::ptr::null())).collect();
    run_until_quiet();
    LATCH.count_down();
    run_until_quiet();
    assert_eq!(LATCH.count(), 1, "one count-down of two leaves it closed");
    LATCH.count_down();
    LATCH.count_down();
    assert_eq!(LATCH.count(), 0);
    let opened: i64 = handles.into_iter().map(await_value).sum();
    assert_eq!(opened, 3, "every waiter passes once the latch opens");
}

/// A timed wait answers `false` once its time runs out, and `true` when the
/// latch opens first — from a task, which must not block the carrier that
/// holds the count-down.
#[test]
fn test_task_latch_timed_wait_in_a_task_sees_a_sibling_open_it() {
    static LATCH: TaskLatch = TaskLatch::new(1);

    extern "C" fn waits_long(_arg: *mut u8) -> i64 {
        i64::from(LATCH.wait_for(Duration::from_secs(5)) == Ok(true))
    }

    extern "C" fn opens(_arg: *mut u8) -> i64 {
        LATCH.count_down();
        0
    }

    let waiter = spawn(waits_long, core::ptr::null());
    // Registered on the latch and its deadline, nothing re-queues the waiter,
    // so the carrier can park to its deadline.
    assert!(run_step(), "the waiter runs and parks");
    assert!(
        !run_step(),
        "a task waiting on a latch and a deadline was run again before either"
    );
    let opener = spawn(opens, core::ptr::null());
    assert_eq!(await_value(opener), 0);
    assert_eq!(await_value(waiter), 1, "the timed wait missed the opening");
}

/// A frame in a timed wait registers on the latch like any waiter, so the
/// count-down that opens it wakes it. A frame that only slept in slices never
/// registers, and the opener below waits out its budget on it.
#[test]
fn test_task_latch_timed_wait_in_a_frame_registers_and_is_woken() {
    const ROUNDS: usize = 40;
    const REGISTRATION_BUDGET: Duration = Duration::from_secs(5);

    for _ in 0..ROUNDS {
        let latch = std::sync::Arc::new(TaskLatch::new(1));
        let opener = std::thread::spawn({
            let latch = std::sync::Arc::clone(&latch);
            move || {
                let started = std::time::Instant::now();
                while latch.registered_waiters() == 0 {
                    if started.elapsed() > REGISTRATION_BUDGET {
                        return false;
                    }
                    std::thread::yield_now();
                }
                latch.count_down();
                true
            }
        });
        assert_eq!(
            latch.wait_for(Duration::from_secs(10)),
            Ok(true),
            "the timed wait missed the opening"
        );
        assert!(
            opener.join().expect("the opener thread joins"),
            "the timed wait never registered on the latch"
        );
        assert_eq!(latch.registered_waiters(), 0, "the waiter left the list");
    }
}

/// A timed wait on a latch nothing opens answers `false`, after its deadline
/// and not long after it.
#[test]
fn test_task_latch_timed_wait_expires() {
    let latch = TaskLatch::new(1);
    let start = std::time::Instant::now();
    assert_eq!(latch.wait_for(Duration::from_millis(20)), Ok(false));
    let waited = start.elapsed();
    assert!(
        waited >= Duration::from_millis(20),
        "answered before its deadline"
    );
    assert!(
        waited < Duration::from_secs(2),
        "overshot its deadline by far"
    );
}

/// Readers share, a writer excludes both readers and writers, and only the
/// writer releases the write side.
#[test]
fn test_task_rwlock_readers_share_and_the_writer_excludes() {
    static RW: TaskRwLock = TaskRwLock::new();
    static GATE: Channel = Channel::unbounded();

    extern "C" fn reader_parks(_arg: *mut u8) -> i64 {
        assert_eq!(RW.read(), Ok(()));
        let value = park_on(&GATE);
        let _ = RW.read_unlock();
        value
    }

    extern "C" fn writer(_arg: *mut u8) -> i64 {
        assert_eq!(RW.write(), Ok(()));
        let _ = RW.write_unlock();
        9
    }

    let reader = spawn(reader_parks, core::ptr::null());
    assert!(run_step(), "the reader takes a read hold and parks");
    assert!(RW.try_read(), "a second reader shares");
    assert_eq!(RW.read_unlock(), Ok(()));
    let writer_task = spawn(writer, core::ptr::null());
    run_until_quiet();
    assert!(!RW.try_write(), "a writer waits while a reader holds");
    assert_eq!(GATE.try_send(2), SendAttempt::Sent);
    assert_eq!(await_value(reader), 2);
    assert_eq!(
        await_value(writer_task),
        9,
        "the writer got in once the reader left"
    );
    assert_eq!(
        RW.read_unlock(),
        Err(NotHeld),
        "no read hold is left to release"
    );
    assert_eq!(RW.write_unlock(), Err(NotHeld), "nor a write hold");
}

/// A read release from a frame that holds no read hold is refused while a task
/// of its carrier reads, and the task's hold still keeps a writer out. Counting
/// readers alone would spend the task's hold and let the writer in beside it.
#[test]
fn test_task_rwlock_refuses_a_read_release_by_a_holder_with_no_read_hold() {
    static RW: TaskRwLock = TaskRwLock::new();
    static GATE: Channel = Channel::unbounded();

    extern "C" fn reader_parks(_arg: *mut u8) -> i64 {
        assert_eq!(RW.read(), Ok(()));
        let value = park_on(&GATE);
        if RW.read_unlock().is_ok() {
            value
        } else {
            -1
        }
    }

    let reader = spawn(reader_parks, core::ptr::null());
    assert!(run_step(), "the reader takes a read hold and parks");
    assert_eq!(
        RW.read_unlock(),
        Err(NotHeld),
        "a frame with no read hold released the task's"
    );
    assert!(!RW.try_write(), "a writer got in beside a reader");
    assert_eq!(GATE.try_send(3), SendAttempt::Sent);
    assert_eq!(
        await_value(reader),
        3,
        "the reader's own release was refused"
    );
    assert!(RW.try_write(), "the last reader out leaves the lock free");
    assert_eq!(RW.write_unlock(), Ok(()));
}

/// A writer's release with another writer in line wakes that writer alone: the
/// waiting readers would find the writer in line and park again.
#[test]
fn test_task_rwlock_write_release_wakes_the_writer_in_line_not_the_readers() {
    static RW: TaskRwLock = TaskRwLock::new();

    extern "C" fn reads(_arg: *mut u8) -> i64 {
        assert_eq!(RW.read(), Ok(()));
        i64::from(RW.read_unlock().is_ok())
    }

    extern "C" fn writes(_arg: *mut u8) -> i64 {
        assert_eq!(RW.write(), Ok(()));
        i64::from(RW.write_unlock().is_ok())
    }

    assert!(RW.try_write());
    let readers: Vec<i64> = (0..2).map(|_| spawn(reads, core::ptr::null())).collect();
    let writer = spawn(writes, core::ptr::null());
    run_until_quiet();
    assert_eq!(RW.waiting_readers(), 2, "both readers wait on the writer");
    assert_eq!(RW.write_unlock(), Ok(()));
    assert_eq!(
        RW.waiting_readers(),
        2,
        "the release woke readers a writer in line still stops"
    );
    assert_eq!(await_value(writer), 1);
    let read: i64 = readers.into_iter().map(await_value).sum();
    assert_eq!(read, 2, "the writer's own release admitted every reader");
}

/// An uncontended acquire registers nowhere, so its release owes nobody a wake;
/// a release by a stranger is refused without one.
#[test]
fn test_task_lock_uncontended_acquire_registers_no_waiter() {
    let lock = TaskLock::new();
    assert_eq!(lock.lock(), Ok(()));
    assert!(
        matches!(lock.release(), Ok(None)),
        "nobody waited, yet the release owes a wake"
    );
    assert!(!lock.is_locked());
    assert!(matches!(lock.release(), Err(NotHeld)));
}

/// `Holder::current` tells a task from its carrier's frame, and two tasks apart.
#[test]
fn test_holder_names_the_task_not_the_thread() {
    static SEEN: AtomicI64 = AtomicI64::new(0);

    extern "C" fn record(_arg: *mut u8) -> i64 {
        match Holder::current() {
            Holder::Task(handle) => {
                SEEN.store(handle, Ordering::SeqCst);
                handle
            }
            Holder::Coro(_) | Holder::Frame(_) => -1,
        }
    }

    assert!(matches!(Holder::current(), Holder::Frame(_)));
    let handle = spawn(record, core::ptr::null());
    assert_eq!(
        await_value(handle),
        handle,
        "a task is held by its own handle"
    );
}

/// Two coroutines resumed on one thread are two holders: a lock the first takes
/// and keeps across a wait refuses the second, and only the first may release
/// it. Reddens when a coroutine is read as its thread's frame.
#[test]
fn test_holder_tells_two_coroutines_of_one_thread_apart() {
    const FIRST: i64 = 11;
    const SECOND: i64 = 12;
    let lock = TaskLock::new();
    let resumed_as = |coroutine: i64| RESUMING.with(|r| r.replace(coroutine));

    let outside = resumed_as(FIRST);
    assert_eq!(Holder::current(), Holder::Coro(FIRST));
    assert!(
        lock.try_lock(),
        "a free lock is taken by the first coroutine"
    );

    resumed_as(SECOND);
    assert_eq!(Holder::current(), Holder::Coro(SECOND));
    let second_took = lock.try_lock();
    let second_released = lock.release().is_ok();

    resumed_as(FIRST);
    let first_released = lock.release().is_ok();
    resumed_as(outside);

    assert!(
        !second_took,
        "the second coroutine must not enter a lock the first holds"
    );
    assert!(!second_released, "only the holder may release the lock");
    assert!(first_released, "the first coroutine releases what it took");
    assert!(!lock.is_locked());
}

/// Run `body` as the frame `coroutine` resumes, and give the thread back.
fn resumed_as<R>(coroutine: i64, body: impl FnOnce() -> R) -> R {
    let outside = RESUMING.with(|r| r.replace(coroutine));
    let answer = body();
    RESUMING.with(|r| r.set(outside));
    answer
}

/// A machine the current frame calls, which nothing resumes here.
fn called_machine() -> i64 {
    const STATE_WORD: i64 = 8;

    extern "C" fn never_resumed(_frame: *mut u8) -> i64 {
        0
    }

    // SAFETY: the block is one state word, zeroed, handed over to the machine.
    unsafe {
        let frame = axle_spawn_args_alloc(STATE_WORD);
        frame.cast::<i64>().write(0);
        axle_coro_create(
            never_resumed,
            frame,
            STATE_WORD,
            core::ptr::null(),
            0,
            0,
            None,
        )
    }
}

/// A function called by a coroutine is the same holder, however deep the call:
/// it re-enters the lock its caller holds and may release it. Reddens when each
/// machine is a holder of its own.
#[test]
fn test_holder_of_a_called_coroutine_is_its_callers() {
    const SPAWNED: i64 = 21;
    let lock = TaskLock::new();
    let (called, deeper) = resumed_as(SPAWNED, || {
        assert!(lock.try_lock());
        let called = called_machine();
        (called, resumed_as(called, called_machine))
    });

    let reentered = resumed_as(called, || {
        assert_eq!(Holder::current(), Holder::Coro(SPAWNED));
        lock.try_lock()
    });
    let released = resumed_as(deeper, || {
        assert_eq!(Holder::current(), Holder::Coro(SPAWNED));
        lock.release().is_ok() && lock.release().is_ok()
    });

    // SAFETY: both handles were minted above on this thread.
    unsafe {
        axle_coro_cancel(deeper);
        axle_coro_cancel(called);
    }
    assert!(reentered, "a callee re-enters its caller's lock");
    assert!(released, "a callee releases what its caller took");
    assert!(!lock.is_locked());
}

/// Called from a plain frame, a machine acts as that frame's thread.
#[test]
fn test_holder_of_a_coroutine_called_by_a_plain_frame_is_the_frame() {
    let frame = Holder::current();
    let called = called_machine();
    let holder = resumed_as(called, Holder::current);
    // SAFETY: the handle was minted above on this thread.
    unsafe { axle_coro_cancel(called) };
    assert!(matches!(frame, Holder::Frame(_)));
    assert_eq!(holder, frame);
}

/// A task joining an OS thread does not hold its carrier: the thread's body
/// waits on a sibling task of the joiner's carrier, and a join that blocked the
/// thread would keep that sibling from ever running.
#[test]
fn test_a_task_joining_a_thread_lets_its_siblings_run() {
    use core::sync::atomic::AtomicBool;
    use std::time::Instant;

    static RELEASED: AtomicBool = AtomicBool::new(false);
    static THREAD: AtomicI64 = AtomicI64::new(0);

    extern "C" fn waits_for_sibling(_arg: *mut u8) -> i64 {
        let start = Instant::now();
        while !RELEASED.load(Ordering::SeqCst) {
            if start.elapsed() > Duration::from_secs(10) {
                return 0;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        1
    }

    extern "C" fn joiner(_arg: *mut u8) -> i64 {
        // SAFETY: the handle was minted on this thread by the test below.
        unsafe { crate::thread::axle_thread_await(THREAD.load(Ordering::SeqCst)) }
    }

    extern "C" fn releaser(_arg: *mut u8) -> i64 {
        RELEASED.store(true, Ordering::SeqCst);
        0
    }

    // SAFETY: the entry is this test's own and takes no argument.
    let thread =
        unsafe { crate::thread::axle_thread_spawn(waits_for_sibling, core::ptr::null_mut(), None) };
    THREAD.store(thread, Ordering::SeqCst);
    let join = spawn(joiner, core::ptr::null());
    // The joiner runs and parks: on the thread's end, or on a timer between two
    // looks at it. Either way it is filed back to be woken, not re-queued.
    assert!(run_step(), "the joiner runs and parks");
    let release = spawn(releaser, core::ptr::null());
    assert_eq!(
        await_value(release),
        0,
        "the sibling ran while the join waited"
    );
    assert_eq!(
        await_value(join),
        1,
        "the thread saw its release and the join its value"
    );
}

/// The verdict a waiting task reports to its awaiter: `1` satisfied, `2` closed.
fn verdict(waited: Result<(), Closed>) -> i64 {
    match waited {
        Ok(()) => 1,
        Err(Closed) => 2,
    }
}

/// A task parked on a latch is counted on its thread's inbox for as long as it
/// is parked, so the thread's idle park waits on that inbox — where the opener's
/// wake is posted — rather than on a poll tick that delays the wake.
#[test]
fn test_a_task_parked_on_a_primitive_is_counted_on_its_inbox() {
    static LATCH: TaskLatch = TaskLatch::new(1);

    extern "C" fn waits(_arg: *mut u8) -> i64 {
        verdict(LATCH.wait())
    }

    let inbox = crate::inbox::current_inbox();
    assert!(!inbox.has_outstanding(), "a fresh thread owes nothing");
    let waiter = spawn(waits, core::ptr::null());
    run_until_quiet();
    assert!(
        inbox.has_outstanding(),
        "a parked wait is invisible to the idle park, which then sleeps on a tick"
    );
    LATCH.count_down();
    assert_eq!(await_value(waiter), 1);
    assert!(!inbox.has_outstanding(), "the wait left its count behind");
}

/// The same count for a wait under a deadline.
#[test]
fn test_a_task_parked_on_a_timed_wait_is_counted_on_its_inbox() {
    static LATCH: TaskLatch = TaskLatch::new(1);

    extern "C" fn waits(_arg: *mut u8) -> i64 {
        i64::from(LATCH.wait_for(Duration::from_secs(30)) == Ok(true))
    }

    let inbox = crate::inbox::current_inbox();
    let waiter = spawn(waits, core::ptr::null());
    run_until_quiet();
    assert!(
        inbox.has_outstanding(),
        "a parked timed wait is not counted"
    );
    LATCH.count_down();
    assert_eq!(await_value(waiter), 1);
    assert!(!inbox.has_outstanding());
}

/// A latch closed while a task waits on it ends the wait with `Closed`, rather
/// than leaving the task parked on a list nothing will ever drain.
#[test]
fn test_task_latch_close_ends_the_wait_of_a_parked_task() {
    static LATCH: TaskLatch = TaskLatch::new(1);

    extern "C" fn waits(_arg: *mut u8) -> i64 {
        verdict(LATCH.wait())
    }

    let waiter = spawn(waits, core::ptr::null());
    run_until_quiet();
    LATCH.close();
    LATCH.close();
    assert_eq!(await_value(waiter), 2, "the wait outlived the latch");
    assert_eq!(LATCH.wait(), Err(Closed), "a closed latch answers at once");
    assert_eq!(LATCH.wait_for(Duration::from_secs(30)), Err(Closed));
}

/// A closure takes nothing away from a latch that already opened.
#[test]
fn test_task_latch_close_after_opening_still_answers_open() {
    let latch = TaskLatch::new(1);
    latch.count_down();
    latch.close();
    assert_eq!(latch.wait(), Ok(()));
    assert_eq!(latch.wait_for(Duration::from_millis(1)), Ok(true));
}

/// A frame in a timed wait is woken by the close, well before its deadline.
#[test]
fn test_task_latch_close_wakes_a_frame_under_a_deadline() {
    let latch = std::sync::Arc::new(TaskLatch::new(1));
    let closer = std::thread::spawn({
        let latch = std::sync::Arc::clone(&latch);
        move || {
            let started = std::time::Instant::now();
            while latch.registered_waiters() == 0 {
                if started.elapsed() > Duration::from_secs(5) {
                    return;
                }
                std::thread::yield_now();
            }
            latch.close();
        }
    });
    let started = std::time::Instant::now();
    assert_eq!(latch.wait_for(Duration::from_secs(30)), Err(Closed));
    assert!(
        started.elapsed() < Duration::from_secs(10),
        "the wait ran to its deadline"
    );
    closer.join().expect("the closer thread joins");
}

/// A semaphore closed with no permit ends the acquire; a permit that was there
/// is still taken.
#[test]
fn test_task_semaphore_close_ends_the_acquire_of_a_parked_task() {
    static PERMITS: TaskSemaphore = TaskSemaphore::new(0);

    extern "C" fn acquires(_arg: *mut u8) -> i64 {
        verdict(PERMITS.acquire())
    }

    let waiter = spawn(acquires, core::ptr::null());
    run_until_quiet();
    PERMITS.close();
    assert_eq!(await_value(waiter), 2);
    PERMITS.release();
    assert_eq!(
        PERMITS.acquire(),
        Ok(()),
        "an available permit outranks the closure"
    );
    assert_eq!(PERMITS.acquire(), Err(Closed));
}

/// A lock closed while a sibling holds it ends the waiter's acquire.
#[test]
fn test_task_lock_close_ends_the_wait_of_a_parked_task() {
    static LOCK: TaskLock = TaskLock::new();

    extern "C" fn wants_lock(_arg: *mut u8) -> i64 {
        verdict(LOCK.lock())
    }

    assert_eq!(LOCK.lock(), Ok(()));
    let waiter = spawn(wants_lock, core::ptr::null());
    run_until_quiet();
    LOCK.close();
    assert_eq!(await_value(waiter), 2);
    assert_eq!(LOCK.lock(), Ok(()), "the holder re-enters its own lock");
    assert_eq!(LOCK.unlock(), Ok(()));
    assert_eq!(LOCK.unlock(), Ok(()));
}

/// A read-write lock closed while a writer holds it ends the waits of the
/// readers and the writer in line, and the writer in line gives its place back.
#[test]
fn test_task_rwlock_close_ends_reader_and_writer_waits() {
    static RW: TaskRwLock = TaskRwLock::new();

    extern "C" fn reads(_arg: *mut u8) -> i64 {
        verdict(RW.read())
    }

    extern "C" fn writes(_arg: *mut u8) -> i64 {
        verdict(RW.write())
    }

    assert!(RW.try_write());
    let reader = spawn(reads, core::ptr::null());
    let writer = spawn(writes, core::ptr::null());
    run_until_quiet();
    assert_eq!(RW.waiting_readers(), 1);
    RW.close();
    assert_eq!(await_value(reader), 2);
    assert_eq!(await_value(writer), 2);
    assert_eq!(RW.write_unlock(), Ok(()));
    assert!(
        RW.try_read(),
        "a writer that left the line still stops the readers"
    );
    assert_eq!(RW.read_unlock(), Ok(()));
}
