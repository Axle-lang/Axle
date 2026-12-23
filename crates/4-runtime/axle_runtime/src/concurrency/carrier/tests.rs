//! The carrier's round trips, driven through its real entries: a spawn and
//! an await, a nested task, a distributed spawn, and a neighbour's rewind
//! beside a parked context.

use alloc::sync::Arc;
use core::sync::atomic::{AtomicI64, AtomicU64, AtomicUsize, Ordering};
use core::time::Duration;
use std::time::Instant;

use crate::arena::{
    axle_arena_finalizers_len, axle_arena_push_finalizer, axle_arena_run_finalizers_to,
};
use crate::channel::{Channel, Received, SendAttempt};
use crate::inbox::{CarrierInbox, Loan};
use crate::injector::{SendBlock, SendTask};
use crate::result_drop::ResultDrop;
use crate::thread::with_tasks;

use super::*;

/// How long a test gives a peer carrier to reach a state before it calls the
/// state missing. Generous: it bounds a failure, and never a passing run.
pub(super) const PEER_DEADLINE: Duration = Duration::from_secs(5);

/// Spin on a thread that is not the one being observed until `ready` answers.
///
/// A peer carrier runs its own loop on its own thread, so the observing
/// thread has nothing to drive and must not take the work it is watching for.
pub(super) fn wait_until(ready: impl Fn() -> bool) -> bool {
    let start = Instant::now();
    while !ready() {
        if start.elapsed() >= PEER_DEADLINE {
            return false;
        }
    }
    true
}

/// A thread's teardown drops the results still posted to it: the rows they were
/// owed to went with its table, and an inbox nothing drains any more must not
/// keep them for the rest of the process.
#[test]
fn test_teardown_drops_the_results_posted_to_an_ending_thread() {
    std::thread::spawn(|| {
        let inbox = crate::inbox::install(Arc::new(CarrierInbox::new()));
        inbox.post_loan(Loan::Completed {
            handle: 5,
            result: 0,
            exception: None,
            result_drop: ResultDrop::None,
        });
        crate::thread_teardown::run();
        assert!(
            inbox.take_loans().is_empty(),
            "a result owed to a table that is gone stayed queued after the teardown"
        );
    })
    .join()
    .expect("the ending thread joins");
}

/// The round trip at the surface: a task is spawned, the thread's own frame
/// drives the loop, and what the task returned is what the await answers.
#[test]
fn test_await_returns_what_the_spawned_task_returned() {
    extern "C" fn answer(_arg: *mut u8) -> i64 {
        42
    }
    let handle = unsafe { axle_task_spawn(answer, core::ptr::null_mut()) };
    assert_ne!(handle, 0, "the carrier hosts a task");
    assert_eq!(unsafe { axle_await(handle) }, 42);
}

/// The argument block the spawn was given is what the task reads — it
/// travels on the block, because no register survives the switch.
#[test]
fn test_the_task_receives_the_argument_it_was_spawned_with() {
    static SEEN: AtomicUsize = AtomicUsize::new(0);

    extern "C" fn record(arg: *mut u8) -> i64 {
        SEEN.store(arg as usize, Ordering::SeqCst);
        0
    }

    let mut value = 0u8;
    let arg = &mut value as *mut u8;
    let handle = unsafe { axle_task_spawn(record, arg) };
    unsafe { axle_await(handle) };
    assert_eq!(SEEN.load(Ordering::SeqCst), arg as usize);
}

/// A task waiting on a task it spawned parks until the child settles, and the
/// value the child returned is what its await answers.
#[test]
fn test_a_task_awaits_a_task_it_spawned() {
    extern "C" fn leaf(_arg: *mut u8) -> i64 {
        7
    }

    extern "C" fn parent(_arg: *mut u8) -> i64 {
        // SAFETY: the entry is this test's own and the argument is null,
        // which `leaf` ignores.
        let child = unsafe { axle_task_spawn(leaf, core::ptr::null_mut()) };
        // SAFETY: `child` was minted by the spawn just above, on this
        // thread's carrier.
        let inner = unsafe { axle_await(child) };
        inner + 1
    }

    let handle = unsafe { axle_task_spawn(parent, core::ptr::null_mut()) };
    assert_eq!(unsafe { axle_await(handle) }, 8);
}

/// A fresh task is entered with `RESUMING` zeroed, whatever id the driving
/// frame carries, and the frame's own comes back after the step — so a drive
/// from inside a resume cannot park the enclosing machine on a handle it never
/// awaited. [`test_a_resumed_task_reads_the_scheduler_state_it_parked_with`]
/// pins the resumed half, which tells carrying the pair from zeroing it.
#[test]
fn test_run_step_enters_a_task_with_resuming_zeroed() {
    static SEEN: AtomicI64 = AtomicI64::new(-1);

    extern "C" fn record_resuming(_arg: *mut u8) -> i64 {
        SEEN.store(crate::coro::RESUMING.with(|r| r.get()), Ordering::SeqCst);
        0
    }

    crate::coro::RESUMING.with(|r| r.set(4242));
    let handle = unsafe { axle_task_spawn(record_resuming, core::ptr::null_mut()) };
    assert_ne!(handle, 0, "the carrier hosts a task");

    assert!(run_step(), "the step runs the task the spawn queued");
    assert_eq!(
        SEEN.load(Ordering::SeqCst),
        0,
        "a task must be entered with `RESUMING` zeroed, not the enclosing id"
    );
    assert_eq!(
        crate::coro::RESUMING.with(|r| r.get()),
        4242,
        "the enclosing frame's `RESUMING` must be restored after the task half"
    );
    // Leave the thread-local neutral: a later test on this same test thread
    // would otherwise see a resume id it never set.
    crate::coro::RESUMING.with(|r| r.set(0));
}

/// A task that parked with a scheduler state of its own comes back under that
/// state, not the carrier's.
///
/// The switch trades `RESUMING` / `PARK_DEP` with the context's own copy
/// ([`crate::task::context_state::ContextState`]). The read is taken *after*
/// the park: the entry read is zero either way.
#[test]
fn test_a_resumed_task_reads_the_scheduler_state_it_parked_with() {
    /// The machine id the task body claims as its own while it runs.
    const TASK_RESUMING: i64 = 2024;
    /// The dependency the task body records as its own.
    const TASK_PARK_DEP: i64 = 77;

    static CHANNEL: Channel = Channel::unbounded();
    /// What the body read back for `RESUMING` after it resumed.
    static RESUMED: AtomicI64 = AtomicI64::new(-1);
    /// What the body read back for `PARK_DEP` after it resumed.
    static RESUMED_DEP: AtomicI64 = AtomicI64::new(-1);

    extern "C" fn sets_state_parks_and_reads(_arg: *mut u8) -> i64 {
        crate::coro::RESUMING.with(|r| r.set(TASK_RESUMING));
        crate::coro::PARK_DEP.with(|d| d.set(TASK_PARK_DEP));
        let Received::Value(_) = CHANNEL.recv() else {
            return -1;
        };
        RESUMED.store(crate::coro::RESUMING.with(|r| r.get()), Ordering::SeqCst);
        RESUMED_DEP.store(crate::coro::PARK_DEP.with(|d| d.get()), Ordering::SeqCst);
        0
    }

    let handle = unsafe { axle_task_spawn(sets_state_parks_and_reads, core::ptr::null_mut()) };
    assert_ne!(handle, 0, "the carrier hosts the task");
    assert!(run_step(), "the task runs and parks on the channel");
    assert_eq!(
        CHANNEL.recv_waiter_count(),
        1,
        "the task is parked on the channel"
    );
    assert_eq!(CHANNEL.try_send(1), SendAttempt::Sent);
    assert_eq!(
        unsafe { axle_await(handle) },
        0,
        "the task resumes and finishes with the value it recorded"
    );
    assert_eq!(
        RESUMED.load(Ordering::SeqCst),
        TASK_RESUMING,
        "a resumed task must read the `RESUMING` it parked with, not the carrier's"
    );
    assert_eq!(
        RESUMED_DEP.load(Ordering::SeqCst),
        TASK_PARK_DEP,
        "a resumed task must read the `PARK_DEP` it parked with, not the carrier's"
    );
}

/// A finished task is consumed, not left behind: the handle is gone, so a
/// second await on it is a raised diagnostic rather than a stale result.
#[test]
fn test_a_consumed_handle_is_no_longer_in_the_table() {
    extern "C" fn answer(_arg: *mut u8) -> i64 {
        3
    }
    let handle = unsafe { axle_task_spawn(answer, core::ptr::null_mut()) };
    assert_eq!(unsafe { axle_await(handle) }, 3);
    let still_filed = with_tasks(|t| t.get(&handle).is_some()).unwrap_or(false);
    assert!(!still_filed, "a consumed handle leaves the table");
}

/// The distributed path, end to end, in both of its shapes: a frame-level
/// spawn published to a peer comes home, and a `send` made here wakes a
/// receive that peer parked.
///
/// **One test, not two: the pool boots once per process** and binds a carrier
/// id only on the booting thread, so a second test on its own libtest thread
/// would file locally and fail the peer assertion.
///
/// Each assertion closes a vacuous pass of another: the thread check catches a
/// local fallback, the value check a block never run, and the waiter count a
/// send racing a receive not yet parked.
#[test]
fn test_a_distributed_spawn_comes_home_and_a_send_wakes_what_a_peer_parked() {
    static RAN_ON: AtomicU64 = AtomicU64::new(0);
    static CHANNEL: Channel = Channel::unbounded();
    static TAKEN: AtomicI64 = AtomicI64::new(-1);

    extern "C" fn record_thread(_arg: *mut u8) -> i64 {
        RAN_ON.store(crate::sync::current_tid(), Ordering::SeqCst);
        42
    }

    extern "C" fn consume(_arg: *mut u8) -> i64 {
        match CHANNEL.recv() {
            Received::Value(value) => {
                TAKEN.store(value, Ordering::SeqCst);
                0
            }
            Received::Closed => -1,
        }
    }

    let _distributed = crate::carrier_registry::test_override::force(true);
    let here = crate::sync::current_tid();

    let handle = unsafe { axle_task_spawn(record_thread, core::ptr::null_mut()) };
    assert_ne!(handle, 0, "the carrier mints a handle for the task");
    // Wait, without driving this thread's loop, until a peer has run the task:
    // an await that came first would take the task back and run it on this very
    // thread (`loan::take_back`), which is a legitimate outcome of the race but
    // not the one this test asserts on.
    assert!(
        wait_until(|| RAN_ON.load(Ordering::SeqCst) != 0),
        "no peer carrier took the distributed task"
    );
    assert_eq!(
        unsafe { axle_await(handle) },
        42,
        "a borrowed task's result is filed in its owner's table"
    );
    assert_ne!(
        RAN_ON.load(Ordering::SeqCst),
        here,
        "a distributed task must run on a peer carrier, not on the frame that spawned it"
    );

    let parked = unsafe { axle_task_spawn(consume, core::ptr::null_mut()) };
    assert_ne!(parked, 0, "the carrier mints a handle for the parking task");
    assert!(
        wait_until(|| CHANNEL.recv_waiter_count() == 1),
        "the peer never parked a receive on the channel"
    );
    assert_eq!(CHANNEL.try_send(42), SendAttempt::Sent);
    assert!(
        wait_until(|| TAKEN.load(Ordering::SeqCst) == 42),
        "a send on this carrier never woke the receive the peer had parked"
    );

    // A thread the registry did not create lends what it spawns once the pool
    // is up, and is posted the result home. Filed in its own table, the task
    // would run only if that thread waited on something.
    let from_outside = std::thread::spawn(|| {
        let _distributed = crate::carrier_registry::test_override::force(true);
        let outside = crate::sync::current_tid();
        let handle = unsafe { axle_task_spawn(record_outside, core::ptr::null_mut()) };
        assert_ne!(handle, 0, "a thread outside the pool mints a handle");
        assert!(
            wait_until(|| OUTSIDE_RAN_ON.load(Ordering::SeqCst) != 0),
            "a spawn from a thread outside the pool never ran while that thread did not wait"
        );
        assert_ne!(OUTSIDE_RAN_ON.load(Ordering::SeqCst), outside);
        let value = unsafe { axle_await(handle) };
        crate::thread_teardown::run();
        value
    })
    .join()
    .expect("the thread outside the pool joins");
    assert_eq!(
        from_outside, 43,
        "a loan's result reached the thread outside the pool that lent it"
    );
}

/// Where [`test_a_distributed_spawn_comes_home_and_a_send_wakes_what_a_peer_parked`]'s
/// task from outside the pool ran.
static OUTSIDE_RAN_ON: AtomicU64 = AtomicU64::new(0);

extern "C" fn record_outside(_arg: *mut u8) -> i64 {
    OUTSIDE_RAN_ON.store(crate::sync::current_tid(), Ordering::SeqCst);
    43
}

/// A task whose awaiter gave up on it still releases its owned result when it
/// ends: the release the spawn was handed travels on the block to the outcome
/// nobody consumes. Zero is the leak; two would be a double free.
#[test]
fn test_an_abandoned_task_releases_its_owned_result_once() {
    static CHANNEL: Channel = Channel::unbounded();
    static RELEASED: AtomicUsize = AtomicUsize::new(0);

    extern "C" fn count_release(_object: *mut u8) {
        RELEASED.fetch_add(1, Ordering::SeqCst);
    }

    extern "C" fn parks_then_allocates(_arg: *mut u8) -> i64 {
        let Received::Value(_) = CHANNEL.recv() else {
            return 0;
        };
        // SAFETY: a plain allocation, which the owned release frees with
        // `libc::free` after the destructor.
        unsafe { libc::malloc(8) as i64 }
    }

    let handle = unsafe {
        axle_task_spawn_releasing(
            parks_then_allocates,
            core::ptr::null_mut(),
            axle_common::abi::ASYNC_DROP_OWNED,
            Some(count_release),
            None,
        )
    };
    assert_ne!(handle, 0, "the carrier hosts the task");
    assert!(run_step(), "the task runs and parks on the channel");
    // SAFETY: `handle` names a task, never a coroutine being resumed.
    unsafe { crate::coro::consume::axle_coro_cancel(handle) };
    assert_eq!(CHANNEL.try_send(1), SendAttempt::Sent);
    let start = Instant::now();
    while RELEASED.load(Ordering::SeqCst) == 0 && start.elapsed() < PEER_DEADLINE {
        run_step();
    }
    assert_eq!(
        RELEASED.load(Ordering::SeqCst),
        1,
        "an abandoned task's owned result must be released exactly once"
    );
}

/// An await on a task its thread lent and no peer has taken takes it back and
/// runs it, rather than waiting for a peer — which, on a thread outside the
/// pool, may never come.
#[test]
fn test_an_await_takes_back_a_lent_task_no_peer_has_taken() {
    use crate::handle_bind::{mint_handle, HandleOwner};
    use crate::stack::block::{Stack, StackLayout};
    use crate::task::tcb::{TaskBody, TaskControlBlock, TaskIdentity};

    extern "C" fn answer(_arg: *mut u8) -> i64 {
        31
    }

    let (answered, answer_of) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let handle = mint_handle(HandleOwner::current());
        let block = TaskControlBlock::prepare(
            TaskIdentity::new("lent", handle),
            Stack::reserve(StackLayout::DEFAULT).expect("the platform maps a stack"),
            TaskBody {
                entry: answer,
                arg: core::ptr::null_mut(),
            },
            crate::task_side::resume_into_task,
        )
        .expect("the platform prepares a task");
        // SAFETY: the block was prepared above and never switched into.
        let work = SendTask::Block(unsafe { SendBlock::new(block) });
        crate::loan::lend(HandleOwner::Unbound, work)
            .expect("this thread's table files the marker");
        let value = unsafe { axle_await(handle) };
        crate::thread_teardown::run();
        answered
            .send(value)
            .expect("the test thread waits for the answer");
    });
    assert_eq!(
        answer_of.recv_timeout(PEER_DEADLINE),
        Ok(31),
        "the awaiter waited for a peer instead of running the task it lent"
    );
}

/// A context parked with objects in its arena keeps them while a neighbour
/// runs on the same carrier and rewinds its own.
///
/// A neighbour's rewind reaching a parked context's list would run destructors
/// over objects their owner still holds. `mem::arena::slot`'s tests pin this
/// against `switch_arena`; this pins it through a real carrier.
///
/// The neighbour's destructor runs (the rewind is not a no-op), the parked one
/// does not (the invariant), and runs at its own exit (parked, not lost).
#[test]
fn test_a_neighbours_rewind_leaves_a_parked_contexts_arena_alone() {
    /// A stable, non-null address for a registration to key on; the
    /// destructors ignore it.
    static ANCHOR: u8 = 0;

    static CHANNEL: Channel = Channel::unbounded();
    /// Destructors the parked context's arena has run.
    static PARKED_RAN: AtomicI64 = AtomicI64::new(0);
    /// Destructors the neighbour's arena has run.
    static NEIGHBOUR_RAN: AtomicI64 = AtomicI64::new(0);

    fn anchor() -> *mut u8 {
        core::ptr::addr_of!(ANCHOR).cast_mut()
    }

    extern "C" fn parked_dtor(_object: *mut u8) {
        PARKED_RAN.fetch_add(1, Ordering::SeqCst);
    }

    extern "C" fn neighbour_dtor(_object: *mut u8) {
        NEIGHBOUR_RAN.fetch_add(1, Ordering::SeqCst);
    }

    /// Leave an object in this context's arena and yield on the channel with
    /// it still there, then rewind this frame's own slice on the way out —
    /// the mark at the entry and the reset at the exit that codegen emits
    /// around every arena-using body.
    extern "C" fn holds_and_parks(_arg: *mut u8) -> i64 {
        let mark = axle_arena_finalizers_len();
        axle_arena_push_finalizer(anchor(), parked_dtor);
        let Received::Value(value) = CHANNEL.recv() else {
            return -1;
        };
        axle_arena_run_finalizers_to(mark);
        value
    }

    /// Do to the running context's arena what that same exit does.
    extern "C" fn neighbour_rewinds(_arg: *mut u8) -> i64 {
        axle_arena_push_finalizer(anchor(), neighbour_dtor);
        // This context's own mark: it registered its destructor into an
        // otherwise empty list, so everything it owes is above zero.
        axle_arena_run_finalizers_to(0);
        0
    }

    let parked = unsafe { axle_task_spawn(holds_and_parks, core::ptr::null_mut()) };
    assert_ne!(parked, 0, "the carrier hosts the parking task");
    assert!(
        run_step(),
        "the parking task runs and yields on the channel"
    );
    assert_eq!(
        CHANNEL.recv_waiter_count(),
        1,
        "the task is waiting on the channel, so its arena is parked beside it"
    );

    let neighbour = unsafe { axle_task_spawn(neighbour_rewinds, core::ptr::null_mut()) };
    assert_ne!(neighbour, 0, "the carrier hosts the neighbour");
    assert_eq!(
        unsafe { axle_await(neighbour) },
        0,
        "the neighbour runs on the very carrier the other task parked on"
    );

    assert_eq!(
        NEIGHBOUR_RAN.load(Ordering::SeqCst),
        1,
        "the neighbour's rewind ran its own destructor"
    );
    assert_eq!(
        PARKED_RAN.load(Ordering::SeqCst),
        0,
        "a neighbour's rewind must not reach a parked context's arena"
    );

    assert_eq!(CHANNEL.try_send(0), SendAttempt::Sent);
    assert_eq!(
        unsafe { axle_await(parked) },
        0,
        "the resumed task takes the value the send carried"
    );
    assert_eq!(
        PARKED_RAN.load(Ordering::SeqCst),
        1,
        "a parked destructor survives the yield and runs at its own context's exit"
    );
}

/// The message a parked task's `catch` bound is its own when it resumes, even
/// though a sibling on the same carrier threw natively while it was parked —
/// the placeholder the binding points at is one thread-local cell, and the
/// switch gives each context its contents back.
#[test]
fn test_a_parked_tasks_caught_message_survives_a_siblings_native_throw() {
    static CHANNEL: Channel = Channel::unbounded();

    extern "C" fn catches_then_parks(_arg: *mut u8) -> i64 {
        // SAFETY: a native throw on this task's own thread, bound at once.
        let bound = unsafe {
            crate::exception::throw_native_str("IllegalStateException", "caught before the park");
            crate::exception::axle_take_exception()
        };
        let Received::Value(_) = CHANNEL.recv() else {
            return -1;
        };
        // SAFETY: `bound` is this thread's placeholder, live for the program.
        let read = unsafe { crate::exception::payload::message_of(bound) };
        i64::from(read == Some("caught before the park"))
    }

    extern "C" fn throws_natively(_arg: *mut u8) -> i64 {
        // SAFETY: as above.
        unsafe {
            crate::exception::throw_native_str(
                "IllegalStateException",
                "a sibling's message, long enough that the buffer has to grow for it",
            );
            crate::exception::axle_take_exception();
        }
        0
    }

    let parked = unsafe { axle_task_spawn(catches_then_parks, core::ptr::null_mut()) };
    assert!(
        run_step(),
        "the catching task runs and parks on the channel"
    );
    assert_eq!(CHANNEL.recv_waiter_count(), 1);
    let sibling = unsafe { axle_task_spawn(throws_natively, core::ptr::null_mut()) };
    assert_eq!(unsafe { axle_await(sibling) }, 0);
    assert_eq!(CHANNEL.try_send(1), SendAttempt::Sent);
    assert_eq!(
        unsafe { axle_await(parked) },
        1,
        "the resumed task read a message that was not the one it caught"
    );
}

/// A raise left in flight when a task parks is that task's: a sibling on the
/// same carrier polls nothing, and the parked task finds it again on resume.
#[test]
fn test_a_raise_in_flight_does_not_leak_to_a_sibling() {
    static CHANNEL: Channel = Channel::unbounded();

    extern "C" fn raises_then_parks(_arg: *mut u8) -> i64 {
        // SAFETY: a native throw on this task's own thread.
        unsafe { crate::exception::throw_native_str("IllegalStateException", "in flight") };
        let Received::Value(_) = CHANNEL.recv() else {
            return -1;
        };
        // SAFETY: reads and clears this thread's slot.
        let still_mine = unsafe { crate::exception::axle_has_exception() };
        // SAFETY: as above.
        unsafe { crate::exception::axle_take_exception() };
        i64::from(still_mine)
    }

    extern "C" fn polls(_arg: *mut u8) -> i64 {
        // SAFETY: reads this thread's slot.
        i64::from(!unsafe { crate::exception::axle_has_exception() })
    }

    let parked = unsafe { axle_task_spawn(raises_then_parks, core::ptr::null_mut()) };
    assert!(run_step(), "the raising task runs and parks");
    assert!(
        !unsafe { crate::exception::axle_has_exception() },
        "the carrier frame gets its own, empty, state back"
    );
    let sibling = unsafe { axle_task_spawn(polls, core::ptr::null_mut()) };
    assert_eq!(
        unsafe { axle_await(sibling) },
        1,
        "a sibling's poll found a raise another task left in flight"
    );
    assert_eq!(CHANNEL.try_send(1), SendAttempt::Sent);
    assert_eq!(
        unsafe { axle_await(parked) },
        1,
        "the parked task lost the raise it left in flight"
    );
}

/// A task that finishes with a raise hands it to its awaiter, with the message
/// it was thrown with — captured on the task's side of the switch, before its
/// exception state is parked.
#[test]
fn test_a_finished_tasks_raise_reaches_its_awaiter() {
    extern "C" fn throws(_arg: *mut u8) -> i64 {
        // SAFETY: a native throw on this task's own thread.
        unsafe { crate::exception::throw_native_str("IllegalStateException", "from the task") };
        0
    }

    let handle = unsafe { axle_task_spawn(throws, core::ptr::null_mut()) };
    assert_eq!(unsafe { axle_await(handle) }, 0);
    // SAFETY: reads and clears this thread's slot.
    let pending = unsafe { crate::exception::axle_has_exception() };
    assert!(pending, "the awaiter sees the task's raise");
    // SAFETY: as above.
    let bound = unsafe { crate::exception::axle_take_exception() };
    // SAFETY: a native re-stash rebuilds the placeholder on this thread.
    let read = unsafe { crate::exception::payload::message_of(bound) };
    assert_eq!(read, Some("from the task"));
}

/// A task a thread outside the pool took back and parked on a channel is woken
/// by a send from a different thread.
///
/// The parked task's block stays in the table of the thread that ran it, and the
/// waiter names that thread's inbox. A wake that looked the handle up instead
/// found no owner for a handle no carrier minted, and was queued on the sender's
/// own table: the awaiting thread then waited for ever, and the timeout below is
/// the failure.
#[test]
fn test_a_task_an_outside_thread_took_back_is_woken_by_a_send_from_another_thread() {
    use crate::handle_bind::{mint_handle, HandleOwner};
    use crate::stack::block::{Stack, StackLayout};
    use crate::task::tcb::{TaskBody, TaskControlBlock, TaskIdentity};

    static CHANNEL: Channel = Channel::unbounded();

    extern "C" fn receives(_arg: *mut u8) -> i64 {
        match CHANNEL.recv() {
            Received::Value(value) => value,
            Received::Closed => -1,
        }
    }

    let (answered, answer_of) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let handle = mint_handle(HandleOwner::current());
        let block = TaskControlBlock::prepare(
            TaskIdentity::new("outside", handle),
            Stack::reserve(StackLayout::DEFAULT).expect("the platform maps a stack"),
            TaskBody {
                entry: receives,
                arg: core::ptr::null_mut(),
            },
            crate::task_side::resume_into_task,
        )
        .expect("the platform prepares a task");
        // SAFETY: the block was prepared above and never switched into.
        let work = SendTask::Block(unsafe { SendBlock::new(block) });
        crate::loan::lend(HandleOwner::Unbound, work)
            .expect("this thread's table files the marker");
        // The await takes the task back, runs it here and parks it on the channel.
        let value = unsafe { axle_await(handle) };
        crate::thread_teardown::run();
        answered
            .send(value)
            .expect("the test thread waits for the answer");
    });
    assert!(
        wait_until(|| CHANNEL.recv_waiter_count() == 1),
        "the task never parked a receive on the channel"
    );
    assert_eq!(CHANNEL.try_send(77), SendAttempt::Sent);
    assert_eq!(
        answer_of.recv_timeout(PEER_DEADLINE),
        Ok(77),
        "a send from another thread never woke the task the outside thread had parked"
    );
}

/// A thread's teardown releases the owned result of a loan nobody will settle,
/// once: the loan carries its release pair for exactly this case.
#[test]
fn test_teardown_releases_the_owned_result_of_a_posted_loan_once() {
    static RELEASED: AtomicUsize = AtomicUsize::new(0);

    extern "C" fn count_release(_object: *mut u8) {
        RELEASED.fetch_add(1, Ordering::SeqCst);
    }

    std::thread::spawn(|| {
        let inbox = crate::inbox::install(Arc::new(CarrierInbox::new()));
        inbox.post_loan(Loan::Completed {
            handle: 6,
            // SAFETY: a plain allocation, which the owned release frees with
            // `libc::free` after the destructor.
            result: unsafe { libc::malloc(8) as i64 },
            exception: None,
            result_drop: ResultDrop::Owned(Some(count_release)),
        });
        crate::thread_teardown::run();
    })
    .join()
    .expect("the ending thread joins");
    assert_eq!(
        RELEASED.load(Ordering::SeqCst),
        1,
        "a loan nobody will settle must release its owned result exactly once"
    );
}
