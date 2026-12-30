//! Coroutine creation, timers, the readiness peek and the event loop that
//! drives them, exercised against the test thread's own task table.

use core::cell::RefCell;
use core::mem;
use core::ptr;
use core::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::time::Instant;

use axle_common::abi::{
    JOIN_STEP_DONE, JOIN_STEP_PENDING, JOIN_STEP_THREW, MACHINE_STATE_DONE, MACHINE_STATE_START,
    SLOT_DROP_JOIN_STATE, SLOT_DROP_KINDS, SLOT_DROP_NONE, SLOT_DROP_OWNED,
};
use axle_common::lang::exception_name;
use axle_common::limits::{ARRAY_CAP_OFFSET, ARRAY_HEADER_SIZE, ARRAY_LEN_OFFSET};

use super::consume::axle_coro_cancel;
use super::create::axle_coro_create;
use super::join::{
    axle_join_begin, axle_join_count, axle_join_finish, axle_join_results, axle_join_step,
};
use super::*;
use crate::carrier::{axle_coro_await, axle_coro_wait_until};
use crate::coro_round::{axle_coro_start, run_one_round, PASSES_PER_ROUND};
use crate::exception;
use crate::handle_bind::{mint_handle, HandleOwner};
use crate::marshal::{self, AxleString};
use crate::spawn_args::axle_spawn_args_alloc;
use crate::thread::with_tasks;
use crate::{refcount, spawn_args};

/// Serialises the tests of this file against each other.
///
/// The task table, the ready set and the event queue are per thread, so a test
/// never sees another's rows. What they share is process-wide: the offload
/// pool, whose pending count every idle park reads to choose how long it
/// sleeps; the latch an OS-thread spawn sets; and the wall clock the timer
/// tests bound their elapsed time against, which a sibling's load stretches.
/// Each test holds this lock for its whole body. A poisoned lock (a panicking
/// test) is recovered so a single failure does not cascade into every sibling.
static TEST_MUTEX: Mutex<()> = Mutex::new(());

/// Take the serialisation lock for the duration of a reactor test,
/// recovering the guard even if a prior test poisoned it.
fn serialize() -> MutexGuard<'static, ()> {
    TEST_MUTEX
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

extern "C" fn guarded_resume(frame: *mut u8) -> i64 {
    unsafe {
        let state = frame as *mut i64;
        let dep = (frame as *mut i64).add(2);
        match *state {
            0 => {
                *state = 1;
                0
            }
            _ => {
                if !axle_coro_is_done(*dep) {
                    return 0;
                }
                let v = axle_coro_await(*dep);
                *state = MACHINE_STATE_DONE;
                41 + v
            }
        }
    }
}

extern "C" fn one_state_resume(frame: *mut u8) -> i64 {
    unsafe {
        *(frame as *mut i64) = MACHINE_STATE_DONE;
    }
    1
}

fn fresh_frame(words: i64) -> *mut u8 {
    unsafe {
        let f = axle_spawn_args_alloc(words * 8);
        *(f as *mut i64) = MACHINE_STATE_START;
        f
    }
}

/// Set by the first segment of [`marks_then_finishes`].
static FIRST_SEGMENT_RAN: AtomicBool = AtomicBool::new(false);

extern "C" fn marks_then_finishes(frame: *mut u8) -> i64 {
    FIRST_SEGMENT_RAN.store(true, Ordering::SeqCst);
    // SAFETY: word 0 of the frame is the `__state` field.
    unsafe { *(frame as *mut i64) = MACHINE_STATE_DONE };
    7
}

/// The first segment of a machine runs at `axle_coro_start`, before anything
/// awaits it, and a machine that never waits is resolved by the time the call
/// returns.
#[test]
fn test_coro_start_runs_the_first_segment_before_any_await() {
    let _guard = serialize();
    FIRST_SEGMENT_RAN.store(false, Ordering::SeqCst);
    // SAFETY: a fresh frame of the size the machine reads, owned by the table.
    unsafe {
        let handle = axle_coro_create(
            marks_then_finishes,
            fresh_frame(1),
            8,
            ptr::null(),
            0,
            0,
            None,
        );
        assert!(
            !FIRST_SEGMENT_RAN.load(Ordering::SeqCst),
            "registering a coroutine runs nothing"
        );
        axle_coro_start(handle);
        assert!(
            FIRST_SEGMENT_RAN.load(Ordering::SeqCst),
            "the first segment did not run at the start"
        );
        assert!(
            axle_coro_is_done(handle),
            "a machine that never waits is resolved after its start"
        );
        assert_eq!(axle_coro_await(handle), 7);
    }
}

/// A machine that yields at its first wait is left parked by the start, and the
/// loop finishes it from where it stopped.
#[test]
fn test_coro_start_leaves_a_waiting_machine_for_the_loop() {
    let _guard = serialize();
    // SAFETY: frames of the sizes the two machines read, owned by the table.
    unsafe {
        let dep = axle_coro_create(one_state_resume, fresh_frame(1), 8, ptr::null(), 0, 0, None);
        let frame = fresh_frame(3);
        *(frame as *mut i64).add(2) = dep;
        let outer = axle_coro_create(guarded_resume, frame, 24, ptr::null(), 0, 0, None);
        axle_coro_start(outer);
        assert!(
            !axle_coro_is_done(outer),
            "a machine that has more to do is not done after its first segment"
        );
        assert_eq!(axle_coro_await(outer), 42);
    }
}

/// A handle that is no coroutine of this thread is left alone.
#[test]
fn test_coro_start_ignores_a_handle_that_is_no_coroutine() {
    let _guard = serialize();
    // SAFETY: the handle names nothing in this thread's table.
    unsafe { axle_coro_start(0) };
}

#[test]
fn test_scheduler_interleaves_coroutine_dependency() {
    let _guard = serialize();
    unsafe {
        let dep = axle_coro_create(one_state_resume, fresh_frame(1), 8, ptr::null(), 0, 0, None);
        let frame = fresh_frame(3);
        *(frame as *mut i64).add(2) = dep;
        let outer = axle_coro_create(guarded_resume, frame, 24, ptr::null(), 0, 0, None);
        assert_eq!(axle_coro_await(outer), 42);
    }
}

#[test]
fn test_timer_resolves_and_loop_parks_until_deadline() {
    use std::time::Duration;
    let _guard = serialize();
    unsafe {
        let t = axle_timer_create(15);
        let started = Instant::now();
        assert_eq!(axle_coro_await(t), 0);
        let elapsed = started.elapsed();
        assert!(elapsed >= Duration::from_millis(14), "{:?}", elapsed);
        assert!(elapsed < Duration::from_millis(500), "{:?}", elapsed);
    }
}

#[test]
fn test_many_timers_share_one_thread_concurrently() {
    use std::time::Duration;
    let _guard = serialize();
    unsafe {
        let started = Instant::now();
        let handles: Vec<i64> = (0..1000).map(|_| axle_timer_create(20)).collect();
        for h in handles {
            assert_eq!(axle_coro_await(h), 0);
        }
        assert!(started.elapsed() < Duration::from_secs(2));
    }
}

#[test]
fn test_wait_until_deadline_then_cancel() {
    let _guard = serialize();
    unsafe {
        let t = axle_timer_create(10_000);
        assert!(!axle_coro_wait_until(t, axle_deadline(10)));
        axle_coro_cancel(t);
        assert_eq!(axle_coro_await(t), 0);
        assert!(exception::axle_has_exception());
        exception::axle_take_exception();
    }
}

#[test]
fn test_wait_until_resolves_within_deadline() {
    let _guard = serialize();
    unsafe {
        let t = axle_timer_create(5);
        assert!(axle_coro_wait_until(t, axle_deadline(1000)));
        assert_eq!(axle_coro_await(t), 0);
    }
}

#[test]
fn test_completed_with_exception_restashes_on_consume() {
    let _guard = serialize();
    extern "C" fn throwing(frame: *mut u8) -> i64 {
        unsafe {
            *(frame as *mut i64) = MACHINE_STATE_DONE;
        }
        marshal::raise(exception_name::ILLEGAL_STATE, "boom from machine");
        0
    }
    unsafe {
        let h = axle_coro_create(throwing, fresh_frame(1), 8, ptr::null(), 0, 0, None);
        assert_eq!(axle_coro_await(h), 0);
        assert!(exception::axle_has_exception());
        exception::axle_take_exception();
    }
}

#[test]
fn test_wrong_verb_both_directions_preserve_the_entry() {
    let _guard = serialize();
    extern "C" fn worker(_: *mut u8) -> i64 {
        5
    }
    unsafe {
        let t = crate::thread::axle_thread_spawn(worker, ptr::null_mut(), None);
        assert_eq!(axle_coro_await(t), 0);
        assert!(exception::axle_has_exception());
        exception::axle_take_exception();
        assert_eq!(crate::thread::axle_thread_await(t), 5);

        let c = axle_coro_create(one_state_resume, fresh_frame(1), 8, ptr::null(), 0, 0, None);
        assert_eq!(crate::thread::axle_thread_await(c), 0);
        assert!(exception::axle_has_exception());
        exception::axle_take_exception();
        assert_eq!(axle_coro_await(c), 1);
    }
}

#[test]
fn test_double_await_raises_illegal_state() {
    let _guard = serialize();
    unsafe {
        let c = axle_coro_create(one_state_resume, fresh_frame(1), 8, ptr::null(), 0, 0, None);
        assert_eq!(axle_coro_await(c), 1);
        assert_eq!(axle_coro_await(c), 0);
        assert!(exception::axle_has_exception());
        exception::axle_take_exception();
    }
}

#[cfg(unix)]
#[test]
fn test_io_pollable_completes_through_the_loop() {
    let _guard = serialize();
    // A real fd kept readable, so each park fires; `None` once then `Some(99)`
    // takes the multi-round path. The test owns the pipe, the mock borrows it.
    struct TwoStep {
        calls: u32,
        read_fd: std::os::fd::RawFd,
    }
    impl IoPollable for TwoStep {
        fn interest(&self) -> PollInterest {
            PollInterest {
                socket: self.read_fd as RawSocketHandle,
                write: false,
            }
        }
        fn try_complete(&mut self) -> Option<i64> {
            self.calls += 1;
            if self.calls >= 2 {
                Some(99)
            } else {
                None
            }
        }
    }
    unsafe {
        let mut fds = [0 as libc::c_int; 2];
        assert_eq!(libc::pipe(fds.as_mut_ptr()), 0, "pipe()");
        // Prime the read end so the reactor keeps waking on it.
        let byte = [0u8; 1];
        assert_eq!(
            libc::write(fds[1], byte.as_ptr().cast(), 1),
            1,
            "prime pipe"
        );
        let h = register_io(Box::new(TwoStep {
            calls: 0,
            read_fd: fds[0],
        }));
        assert!(!axle_coro_is_done(h));
        assert_eq!(axle_coro_await(h), 99);
        libc::close(fds[0]);
        libc::close(fds[1]);
    }
}

#[test]
fn test_offload_is_awaited_not_joined() {
    let _guard = serialize();
    unsafe {
        let h = register_offload(|| OffloadOutcome::ok(123));
        assert_eq!(axle_coro_await(h), 123);

        let h2 = register_offload(|| OffloadOutcome::ok(5));
        assert_eq!(crate::thread::axle_thread_await(h2), 0);
        assert!(exception::axle_has_exception());
        exception::axle_take_exception();
        assert_eq!(axle_coro_await(h2), 5);
    }
}

#[test]
fn test_coro_create_rejects_undersized_frame() {
    let _guard = serialize();
    unsafe {
        let frame = axle_spawn_args_alloc(8);
        // Declare a sub-word frame_size even though the allocation is
        // larger — the descriptor's size is what the scheduler trusts.
        let h = axle_coro_create(one_state_resume, frame, 4, ptr::null(), 0, 0, None);
        assert_eq!(h, 0, "undersized frame must not yield a real handle");
        assert!(exception::axle_has_exception());
        exception::axle_take_exception();
        // Release the test allocation (create did not take ownership).
        spawn_args::axle_spawn_args_free(frame, 8);
    }
}

#[test]
fn test_is_done_never_drives_a_live_coroutine() {
    let _guard = serialize();
    unsafe {
        let h = axle_coro_create(one_state_resume, fresh_frame(1), 8, ptr::null(), 0, 0, None);
        assert!(!axle_coro_is_done(h));
        assert_eq!(axle_coro_await(h), 1);
    }
}

#[test]
fn test_cancel_frees_a_resolved_future_string_result() {
    let _guard = serialize();
    // A second cancel must be a no-op (a double free aborts), and a
    // `ResultDrop::None` result must be left alone.
    let raw = AxleString::from_rust("cancel me".to_string()).into_raw_i64();
    let id = mint_handle(HandleOwner::current());
    with_tasks(|t| t.insert_done(id, raw, None, types::ResultDrop::String))
        .expect("a live thread always has a task table");
    unsafe { axle_coro_cancel(id) };
    assert!(
        with_tasks(|t| t.get(&id).is_none()).expect("a live thread always has a task table"),
        "cancel must remove the Done entry"
    );
    // Second cancel: entry gone → no free, no double-free.
    unsafe { axle_coro_cancel(id) };

    // A plain-i64 Done (`ResultDrop::None`) is untouched by cancel.
    let plain = mint_handle(HandleOwner::current());
    with_tasks(|t| t.insert_done(plain, 12345, None, types::ResultDrop::None))
        .expect("a live thread always has a task table");
    unsafe { axle_coro_cancel(plain) };
    assert!(with_tasks(|t| t.get(&plain).is_none()).expect("a live thread always has a task table"));
}

/// A resolved `Future<Shared<T>>` cancelled (not awaited) must release
/// its strong reference exactly once. An extra reference keeps the block
/// alive across the cancel, so the final decrement reads `1` (last strong)
/// only if the cancel decremented exactly once.
#[test]
fn test_cancel_frees_a_resolved_future_shared_result() {
    let _guard = serialize();
    let ptr = refcount::axle_shared_alloc(8);
    assert!(!ptr.is_null());
    refcount::axle_refcount_increment(ptr);
    let id = mint_handle(HandleOwner::current());
    with_tasks(|t| t.insert_done(id, ptr as i64, None, types::ResultDrop::Shared(None)))
        .expect("a live thread always has a task table");
    unsafe { axle_coro_cancel(id) };
    assert!(
        with_tasks(|t| t.get(&id).is_none()).expect("a live thread always has a task table"),
        "cancel must remove the Done entry"
    );
    // This thread's own extra strong ref (the `axle_refcount_increment`
    // above) is released here; `1` proves this is the LAST strong drop —
    // i.e. cancel's release already consumed the other one.
    assert_eq!(
        refcount::axle_refcount_decrement(ptr),
        1,
        "cancel must have released exactly one strong reference"
    );
    refcount::axle_shared_free(ptr);
}

static OWNED_RESULT_DTOR_CALLED: AtomicBool = AtomicBool::new(false);

extern "C" fn owned_result_dtor(_ptr: *mut u8) {
    OWNED_RESULT_DTOR_CALLED.store(true, Ordering::SeqCst);
}

/// A resolved `Future<T>` (a plain owned class, not `Shared<T>`)
/// cancelled before being awaited must run the class destructor then
/// release the allocation, generalising the string case to
/// `ResultDrop::Owned`. A real `libc::malloc` allocation stands in for
/// the class instance (the exact shape `ResultDrop::Owned` releases);
/// the destructor is a real function pointer that flips a flag, so the
/// test observes the release without touching freed memory.
#[test]
fn test_cancel_frees_a_resolved_future_owned_result_and_runs_dtor() {
    let _guard = serialize();
    OWNED_RESULT_DTOR_CALLED.store(false, Ordering::SeqCst);
    // SAFETY: a plain 8-byte allocation, freed by `ResultDrop::Owned`'s
    // `libc::free` inside `axle_coro_cancel` below — never touched
    // again after that.
    let ptr = unsafe { libc::malloc(8) };
    assert!(!ptr.is_null());
    let id = mint_handle(HandleOwner::current());
    with_tasks(|t| {
        t.insert_done(
            id,
            ptr as i64,
            None,
            types::ResultDrop::Owned(Some(owned_result_dtor)),
        )
    })
    .expect("a live thread always has a task table");
    unsafe { axle_coro_cancel(id) };
    assert!(
        with_tasks(|t| t.get(&id).is_none()).expect("a live thread always has a task table"),
        "cancel must remove the Done entry"
    );
    assert!(
        OWNED_RESULT_DTOR_CALLED.load(Ordering::SeqCst),
        "cancel of a resolved Future<T> (owned object) must run the class destructor"
    );
}

/// Carrier-per-core guarantee: a spawned thread drives its own
/// event loop to completion — its own thread-local task table + reactor,
/// lazily created on first use, independent of the main thread's. If
/// either the table or the poller were global, the spawned thread would
/// have no independent loop to park/resume on and this would hang or the
/// timer would never resolve.
#[test]
fn test_spawned_thread_drives_its_own_event_loop() {
    let _guard = serialize();
    let joined = std::thread::spawn(|| {
        // This thread has never touched the scheduler; its `TASKS`
        // table and `POLLER` are created here, independent of main's.
        // SAFETY: a `Future<void>` timer resolved by this thread's own loop.
        unsafe {
            let t = axle_timer_create(5); // resolves after ~5ms
            axle_coro_await(t) // drives THIS thread's loop to completion
        }
    })
    .join()
    .expect("the spawned event-loop thread must not panic");
    assert_eq!(joined, 0, "the timer future resolves to void (0)");
}

/// Handle affinity: a handle minted on one thread lives ONLY in that
/// thread's table. A `Done` handle main can consume is *absent* from another
/// thread's table — a consume there misses rather than taking main's entry.
/// This is the runtime backstop behind E0729's compile-time ban on a task
/// handle crossing a `spawn`.
#[test]
fn test_future_handle_is_thread_local() {
    let _guard = serialize();
    let h = mint_handle(HandleOwner::current());
    with_tasks(|t| t.insert_done(h, 42, None, types::ResultDrop::None))
        .expect("a live thread always has a task table");
    // On THIS (main) thread the handle is present and done.
    assert!(
        unsafe { axle_coro_is_done(h) },
        "the Done handle must read done on its owning thread"
    );
    // A different thread's table does not contain it → a miss, not main's entry.
    let seen_on_other =
        std::thread::spawn(move || matches!(consume::try_consume(h), consume::Consume::Missing))
            .join()
            .expect("peek thread must not panic");
    assert!(
        seen_on_other,
        "a handle from another thread must be invisible (thread-local table)"
    );
    // Consume on the owning thread so the entry does not linger.
    unsafe { axle_coro_cancel(h) };
}

/// The user pointer of a header-bearing `i64[values.len()]` buffer in the
/// runtime's dynamic-array layout, built from the `axle_common::limits`
/// constants rather than through the producer — so the release under test
/// reads a header the test wrote independently of it.
fn i64_array_with_header(values: &[i64]) -> *mut u8 {
    let header = ARRAY_HEADER_SIZE as usize;
    let data = mem::size_of_val(values);
    // SAFETY: a fresh `header + data`-byte allocation, fully written below
    // before the pointer escapes.
    let base = unsafe { libc::malloc(header + data) as *mut u8 };
    assert!(
        !base.is_null(),
        "the test's own buffer allocation must succeed"
    );
    unsafe {
        let cap_ptr = base.offset((header as i64 + ARRAY_CAP_OFFSET) as isize) as *mut i64;
        let len_ptr = base.offset((header as i64 + ARRAY_LEN_OFFSET) as isize) as *mut i64;
        *cap_ptr = values.len() as i64;
        *len_ptr = values.len() as i64;
        ptr::copy_nonoverlapping(values.as_ptr(), base.add(header) as *mut i64, values.len());
        base.add(header)
    }
}

thread_local! {
    /// How many times [`counting_dtor`] ran on this thread — the join's
    /// releases of the element values it owns, counted.
    static ELEM_RELEASES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

extern "C" fn counting_dtor(_: *mut u8) {
    ELEM_RELEASES.with(|n| n.set(n.get() + 1));
}

/// A settled child holding one owned heap value, released through
/// [`counting_dtor`] — a `Future<T>` for a class `T`, as a join collects it.
fn done_child_with_owned_value() -> i64 {
    // SAFETY: a plain allocation the join's `Owned` release frees with `libc::free`.
    let value = unsafe { libc::malloc(8) } as i64;
    let id = mint_handle(HandleOwner::current());
    with_tasks(|t| {
        t.insert_done(
            id,
            value,
            None,
            types::ResultDrop::Owned(Some(counting_dtor)),
        )
    })
    .expect("a live thread always has a task table");
    id
}

/// A join's collector over `children`, releasing each element through
/// [`counting_dtor`].
fn collector_over(children: &[i64]) -> *mut u8 {
    let buffer = i64_array_with_header(children);
    // SAFETY: the header-bearing buffer above, handed to the join here.
    unsafe {
        axle_join_begin(
            buffer,
            children.len() as i64,
            SLOT_DROP_OWNED,
            Some(counting_dtor),
        )
    }
}

/// The collector kind reaches its own release through the frame-slot decoder,
/// and nowhere else: a result or element kind carrying it decodes to `None`,
/// the leak-safe default, so a value is never treated as a collector.
#[test]
fn test_join_state_drop_kind_maps_to_its_release() {
    use crate::coro::types::{ResultDrop, SlotDrop};

    assert!(matches!(
        SlotDrop::from_abi(SLOT_DROP_JOIN_STATE, None),
        SlotDrop::JoinCollector
    ));
    assert!(matches!(
        ResultDrop::from_abi(SLOT_DROP_JOIN_STATE, None),
        ResultDrop::None
    ));
    // SAFETY: a null slot — a frame cancelled with no collector — is the case
    // the release guards.
    unsafe { SlotDrop::JoinCollector.release(0) };
}

/// Every kind of the ABI has its release. The decoders answer an unknown kind with no
/// release at all, so one added to the ABI alone would leak and say nothing.
#[test]
fn test_drop_kind_each_of_the_abi_decodes_to_a_release() {
    use crate::coro::types::{ResultDrop, SlotDrop};

    for kind in SLOT_DROP_KINDS {
        let in_a_slot = SlotDrop::from_abi(kind, None);
        let of_a_value = ResultDrop::from_abi(kind, None);
        let slot_is_released = !matches!(in_a_slot, SlotDrop::Value(ResultDrop::None));
        let value_is_released = !matches!(of_a_value, ResultDrop::None);

        assert_eq!(slot_is_released, kind != SLOT_DROP_NONE, "kind {kind}");
        let describes_a_value = kind != SLOT_DROP_NONE && kind != SLOT_DROP_JOIN_STATE;
        assert_eq!(value_is_released, describes_a_value, "kind {kind}");
    }
}

/// A discriminant outside the ABI releases nothing, in either decoder: the
/// leak-safe direction, never a free of a value that may not be owned.
#[test]
fn test_drop_kind_outside_the_abi_decodes_to_no_release() {
    use crate::coro::types::{ResultDrop, SlotDrop};

    const UNKNOWN_KIND: i64 = 9_999;

    assert!(matches!(
        ResultDrop::from_abi(UNKNOWN_KIND, None),
        ResultDrop::None
    ));
    assert!(matches!(
        SlotDrop::from_abi(UNKNOWN_KIND, None),
        SlotDrop::Value(ResultDrop::None)
    ));
}

/// A join cancelled while parked releases the values it collected and cancels
/// the children it had not reached: a `.timeout` on `Future::all` is its only
/// cancel, and neither the values nor the pending children have another owner.
#[test]
fn test_join_cancel_releases_collected_values_and_cancels_the_rest() {
    let _guard = serialize();
    ELEM_RELEASES.with(|n| n.set(0));
    let collected = done_child_with_owned_value();
    // SAFETY: a timer far in the future, so the join parks on it.
    let pending = unsafe { axle_timer_create(60_000) };
    let js = collector_over(&[collected, pending]);
    // SAFETY: the live collector minted above.
    let step = unsafe { axle_join_step(js) };
    assert_eq!(step, JOIN_STEP_PENDING, "the join parks on the timer");
    PARK_DEP.with(|d| d.set(0));

    // SAFETY: the collector, released once as a cancelled join's frame would.
    unsafe { join::drop_join_state(js) };
    assert_eq!(
        ELEM_RELEASES.with(std::cell::Cell::get),
        1,
        "the collected value must be released exactly once"
    );
    assert!(
        with_tasks(|t| t.get(&pending).is_none()).expect("a live thread always has a task table"),
        "the child the join never reached must be cancelled with it"
    );
}

/// A join that settles by throwing releases the values the other children
/// produced: the exception is what the awaiter gets, and nothing else holds
/// them.
#[test]
fn test_join_that_throws_releases_the_values_beside_it() {
    let _guard = serialize();
    ELEM_RELEASES.with(|n| n.set(0));
    let first = done_child_with_owned_value();
    // A handle the table does not hold: the join records a failure for it.
    let missing = mint_handle(HandleOwner::current());
    let last = done_child_with_owned_value();
    let js = collector_over(&[first, missing, last]);
    // SAFETY: the live collector minted above.
    let step = unsafe { axle_join_step(js) };
    assert_eq!(
        step, JOIN_STEP_THREW,
        "the missing child settles as a failure"
    );

    // SAFETY: the terminal step's reclaim, which re-stashes the failure.
    unsafe { axle_join_finish(js) };
    let raised = crate::coro_scheduler::capture_pending()
        .expect("the throw path re-stashes the first failure");
    // SAFETY: the test is this capture's only owner.
    unsafe { raised.discard() };
    assert_eq!(
        ELEM_RELEASES.with(std::cell::Cell::get),
        2,
        "both values beside the failure must be released exactly once"
    );
}

/// A join that settles with values exposes them in place and stops releasing
/// them: the array codegen narrows them into owns them from there, and the
/// collector frees only its own buffer.
#[test]
fn test_join_results_handed_on_are_not_released_by_the_collector() {
    let _guard = serialize();
    ELEM_RELEASES.with(|n| n.set(0));
    let first = done_child_with_owned_value();
    let second = done_child_with_owned_value();
    let js = collector_over(&[first, second]);
    // SAFETY: the live collector minted above.
    let step = unsafe { axle_join_step(js) };
    assert_eq!(step, JOIN_STEP_DONE, "both children hold values");

    // SAFETY: the live collector, whose cursor reached `count`.
    let (count, results) = unsafe { (axle_join_count(js), axle_join_results(js)) };
    assert_eq!(count, 2, "one result per child");
    // SAFETY: `results` points at `count` collected words, valid until the
    // collector is reclaimed below.
    let values = unsafe { std::slice::from_raw_parts(results, count as usize) }.to_vec();
    assert!(
        values.iter().all(|&v| v != 0),
        "each child's value is exposed"
    );

    // SAFETY: the terminal step's reclaim; no exception is held.
    unsafe { axle_join_finish(js) };
    assert_eq!(
        ELEM_RELEASES.with(std::cell::Cell::get),
        0,
        "values handed on are the array's to release, not the collector's"
    );
    for value in values {
        // SAFETY: the plain allocation `done_child_with_owned_value` made,
        // released here in the array's place.
        unsafe { libc::free(value as *mut libc::c_void) };
    }
}

/// A re-entry guard on a handle this table does not hold reads it ready, so the
/// machine reaches the consume that raises the miss instead of parking on a
/// dependency nothing will ever settle.
#[test]
fn test_is_done_reads_an_absent_handle_ready_and_records_no_dependency() {
    let _guard = serialize();
    let absent = mint_handle(HandleOwner::current());
    RESUMING.with(|r| r.set(1));
    PARK_DEP.with(|d| d.set(0));
    // SAFETY: any `i64` is acceptable input to the peek.
    let ready = unsafe { axle_coro_is_done(absent) };
    let dep = PARK_DEP.with(|d| d.get());
    RESUMING.with(|r| r.set(0));
    assert!(
        ready,
        "an absent handle must read ready, so its consume raises"
    );
    assert_eq!(dep, 0, "an absent handle is no dependency to park on");
}

/// Rounds an abandoned machine is given to reach its end.
const ROUNDS_TO_THE_END: usize = 8;

/// A cancel gives up the wait, never the work: a machine of the batch cancelled
/// before its turn runs on through its later segments, and the result nobody
/// awaits is released once.
#[test]
fn test_cancel_of_a_batch_member_lets_it_run_to_its_end_and_releases_its_result_once() {
    use std::sync::atomic::{AtomicI64, AtomicUsize};

    const SECOND_SEGMENT: i64 = 1;
    static TARGET: AtomicI64 = AtomicI64::new(0);
    static SEGMENTS_RUN: AtomicUsize = AtomicUsize::new(0);
    static RELEASED: AtomicUsize = AtomicUsize::new(0);

    extern "C" fn count_release(_object: *mut u8) {
        RELEASED.fetch_add(1, Ordering::SeqCst);
    }
    extern "C" fn cancels_the_target(frame: *mut u8) -> i64 {
        // SAFETY: word 0 of a live frame is the `__state` word.
        unsafe { *(frame as *mut i64) = MACHINE_STATE_DONE };
        // SAFETY: the target is a coroutine of the batch this resume belongs to.
        unsafe { axle_coro_cancel(TARGET.load(Ordering::SeqCst)) };
        0
    }
    extern "C" fn two_segments_then_an_object(frame: *mut u8) -> i64 {
        SEGMENTS_RUN.fetch_add(1, Ordering::SeqCst);
        let state = frame as *mut i64;
        // SAFETY: word 0 of a live frame is the `__state` word, and the object
        // is a plain allocation the owned release frees after the destructor.
        unsafe {
            if *state != SECOND_SEGMENT {
                *state = SECOND_SEGMENT;
                return 0;
            }
            *state = MACHINE_STATE_DONE;
            libc::malloc(8) as i64
        }
    }

    let _guard = serialize();
    unsafe {
        let canceller = axle_coro_create(
            cancels_the_target,
            fresh_frame(1),
            8,
            ptr::null(),
            0,
            0,
            None,
        );
        let target = axle_coro_create(
            two_segments_then_an_object,
            fresh_frame(1),
            8,
            ptr::null(),
            0,
            SLOT_DROP_OWNED,
            Some(count_release),
        );
        TARGET.store(target, Ordering::SeqCst);
        for _ in 0..ROUNDS_TO_THE_END {
            run_one_round();
        }
        assert_eq!(axle_coro_await(canceller), 0);
        assert_eq!(
            SEGMENTS_RUN.load(Ordering::SeqCst),
            2,
            "the abandoned machine runs both its segments"
        );
        assert_eq!(
            RELEASED.load(Ordering::SeqCst),
            1,
            "a result nobody awaits is released exactly once"
        );
        assert!(
            with_tasks(|t| t.get(&target).is_none()).expect("a live thread has a task table"),
            "the finished machine leaves no row"
        );
    }
}

/// The budgeted look at the reactor harvests an armed socket without a park.
///
/// A thread whose steps all make progress never reaches the idle park, the only
/// other place readiness is taken from the event queue. The ready set stays empty
/// for the first `STEPS_BETWEEN_REACTOR_LOOKS - 1` looks and holds the socket on the
/// next one, so the round that follows settles the future: with no look the set
/// is never filled and the future stays pending.
#[test]
fn test_the_budgeted_reactor_look_harvests_an_armed_socket_without_a_park() {
    use std::io::Write as _;
    use std::net::{TcpListener, TcpStream};
    use std::time::Duration;

    use crate::coro_scheduler::{
        advance_io_round, look_at_reactor_on_budget, STEPS_BETWEEN_REACTOR_LOOKS,
    };

    /// The raw handle the reactor watches, spelt per platform.
    fn raw_of(stream: &TcpStream) -> RawSocketHandle {
        #[cfg(unix)]
        {
            use std::os::fd::AsRawFd;
            stream.as_raw_fd() as RawSocketHandle
        }
        #[cfg(windows)]
        {
            use std::os::windows::io::AsRawSocket;
            stream.as_raw_socket() as RawSocketHandle
        }
    }

    struct ReadableNow {
        socket: RawSocketHandle,
    }
    impl IoPollable for ReadableNow {
        fn interest(&self) -> PollInterest {
            PollInterest {
                socket: self.socket,
                write: false,
            }
        }
        fn try_complete(&mut self) -> Option<i64> {
            Some(7)
        }
    }

    let _guard = serialize();
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind a loopback listener");
    let mut client = TcpStream::connect(listener.local_addr().expect("the bound address"))
        .expect("connect to the listener");
    let (server, _) = listener.accept().expect("accept the connection");
    server.set_nonblocking(true).expect("non-blocking");
    client
        .write_all(b"x")
        .expect("make the server end readable");
    // Let the kernel report the byte before the first look asks for it.
    std::thread::sleep(Duration::from_millis(50));

    // Armed, not attempted: the future settles only once the reactor reports it.
    let handle = register_io(Box::new(ReadableNow {
        socket: raw_of(&server),
    }));
    for _ in 1..STEPS_BETWEEN_REACTOR_LOOKS {
        look_at_reactor_on_budget();
    }
    assert!(
        !advance_io_round(),
        "a look before the budget harvested the socket"
    );
    look_at_reactor_on_budget();
    assert!(
        advance_io_round(),
        "the look at the budget never filled the ready set"
    );
    // SAFETY: `handle` names an IO future of this thread's table, awaited once.
    assert_eq!(unsafe { axle_coro_await(handle) }, 7);
}

thread_local! {
    /// The words the release of [`EndedAtOnce`] was given.
    static GIVEN_BACK: RefCell<Vec<i64>> = const { RefCell::new(Vec::new()) };
}

/// An operation that ends at its first attempt with a word somebody owns.
struct EndedAtOnce {
    word: i64,
}

impl IoPollable for EndedAtOnce {
    fn interest(&self) -> PollInterest {
        PollInterest {
            socket: 0,
            write: false,
        }
    }

    fn try_complete(&mut self) -> Option<i64> {
        Some(self.word)
    }

    fn unclaimed(&self) -> ResultDrop {
        ResultDrop::Native(|word| GIVEN_BACK.with_borrow_mut(|words| words.push(word)))
    }
}

/// A result given up after its operation ended is released once; one that was
/// awaited is the program's, and the runtime leaves it alone.
#[test]
fn test_io_result_is_released_when_given_up_and_not_when_awaited() {
    const ABANDONED: i64 = 11;
    const TAKEN: i64 = 12;

    let _guard = serialize();
    let abandoned = register_io_eager(Box::new(EndedAtOnce { word: ABANDONED }));
    let taken = register_io_eager(Box::new(EndedAtOnce { word: TAKEN }));
    // SAFETY: both handles name IO futures of this thread's table; the repeated
    // cancel and the late one find no row.
    unsafe {
        axle_coro_cancel(abandoned);
        axle_coro_cancel(abandoned);
        assert_eq!(axle_coro_await(taken), TAKEN);
        axle_coro_cancel(taken);
    }
    assert_eq!(GIVEN_BACK.take(), [ABANDONED]);
}

/// A frame too small for the state word.
const SHORT_FRAME_BYTES: i64 = 7;

/// The refused frame goes back to the pool, so the next allocation of its size
/// is the same block: the runtime owns the frame from the call on.
#[test]
fn test_create_a_too_small_frame_is_released_on_refusal() {
    let _guard = serialize();
    // SAFETY: the block is minted at `SHORT_FRAME_BYTES` and handed to the
    // runtime, which releases it on the refusal.
    unsafe {
        let frame = axle_spawn_args_alloc(SHORT_FRAME_BYTES);
        assert!(!frame.is_null());
        let handle = axle_coro_create(
            one_state_resume,
            frame,
            SHORT_FRAME_BYTES,
            ptr::null(),
            0,
            0,
            None,
        );
        assert_eq!(handle, 0, "a refused frame mints no handle");
        let raised = exception::axle_take_exception();
        assert!(!raised.is_null(), "the refusal raises");
        exception::axle_exception_free(raised);
        let again = axle_spawn_args_alloc(SHORT_FRAME_BYTES);
        assert_eq!(again, frame, "the refused frame was not released");
        spawn_args::axle_spawn_args_free(again, SHORT_FRAME_BYTES);
    }
}

/// How many times [`sleeps_on_a_timer`] has been resumed.
static TIMER_SLEEPER_RESUMES: AtomicUsize = AtomicUsize::new(0);

/// The milliseconds [`sleeps_on_a_timer`] waits: long beside the rounds the
/// test drives meanwhile.
const SLEEPER_MS: i64 = 200;

/// The rounds driven while the sleeper's timer has not fired.
const ROUNDS_BEFORE_THE_DEADLINE: usize = 32;

/// The frame of [`sleeps_on_a_timer`]: the state, then the timer handle.
const SLEEPER_FRAME_WORDS: i64 = 2;

/// The state [`sleeps_on_a_timer`] waits in once its timer exists.
const SLEEPER_ON_ITS_TIMER: i64 = 1;

/// A machine that waits on a timer of its own, counting its resumes.
extern "C" fn sleeps_on_a_timer(frame: *mut u8) -> i64 {
    TIMER_SLEEPER_RESUMES.fetch_add(1, Ordering::SeqCst);
    // SAFETY: a two-word frame: the state, then the timer handle.
    unsafe {
        let state = frame as *mut i64;
        let timer = (frame as *mut i64).add(1);
        if *state == MACHINE_STATE_START {
            *timer = axle_timer_create(SLEEPER_MS);
            *state = SLEEPER_ON_ITS_TIMER;
        }
        if !axle_coro_is_done(*timer) {
            return 0;
        }
        axle_coro_await(*timer);
        *state = MACHINE_STATE_DONE;
        1
    }
}

/// A machine parked on a timer is resumed by its deadline, not by every round
/// of the loop in between: the round asks only what something moved.
#[test]
fn test_a_coroutine_parked_on_a_timer_is_not_resumed_before_its_deadline() {
    let _guard = serialize();
    TIMER_SLEEPER_RESUMES.store(0, Ordering::SeqCst);
    // SAFETY: a fresh two-word frame, owned by the table.
    unsafe {
        let handle = axle_coro_create(
            sleeps_on_a_timer,
            fresh_frame(SLEEPER_FRAME_WORDS),
            SLEEPER_FRAME_WORDS * mem::size_of::<i64>() as i64,
            ptr::null(),
            0,
            0,
            None,
        );
        axle_coro_start(handle);
        for _ in 0..ROUNDS_BEFORE_THE_DEADLINE {
            run_one_round();
        }
        let resumed_before = TIMER_SLEEPER_RESUMES.load(Ordering::SeqCst);
        assert_eq!(
            resumed_before, 1,
            "only the first segment ran before the deadline"
        );
        assert_eq!(axle_coro_await(handle), 1);
    }
}

/// The state [`goes_round_its_loop`] is in at every turn.
const LOOPING: i64 = 1;

/// A machine whose loop comes back to the state it left with nothing to wait
/// for, as one whose awaited calls answer at once does. Word 1 counts its turns
/// down.
extern "C" fn goes_round_its_loop(frame: *mut u8) -> i64 {
    // SAFETY: a two-word frame: the state, then the turns left.
    unsafe {
        let state = frame as *mut i64;
        let turns_left = state.add(1);
        if *turns_left == 0 {
            *state = MACHINE_STATE_DONE;
            return LOOP_RESULT;
        }
        *turns_left -= 1;
        *state = LOOPING;
        0
    }
}

/// What [`goes_round_its_loop`] answers at the end.
const LOOP_RESULT: i64 = 9;

/// A machine about to make `turns` turns, already in its loop, and its frame.
fn looping_machine(turns: usize) -> (i64, *const i64) {
    const FRAME_WORDS: i64 = 2;
    let frame = fresh_frame(FRAME_WORDS);
    // SAFETY: a fresh two-word frame, which the table owns from the create on.
    let handle = unsafe {
        *(frame as *mut i64) = LOOPING;
        *(frame as *mut i64).add(1) = turns as i64;
        axle_coro_create(
            goes_round_its_loop,
            frame,
            FRAME_WORDS * mem::size_of::<i64>() as i64,
            ptr::null(),
            0,
            0,
            None,
        )
    };
    (handle, frame as *const i64)
}

/// A turn that comes back to the same state has still run: nothing it waits for
/// is pending, so the thread has no reason to sleep before the next one.
#[test]
fn test_a_round_that_brings_a_loop_back_to_its_state_is_progress() {
    let _guard = serialize();
    let turns = PASSES_PER_ROUND - 1;
    let (handle, _) = looping_machine(turns);
    assert!(run_one_round(), "the loop moved on");
    // SAFETY: the handle just created on this thread.
    unsafe {
        assert!(axle_coro_is_done(handle), "one round makes every turn");
        assert_eq!(axle_coro_await(handle), LOOP_RESULT);
    }
}

/// A loop that never sleeps gives the rest of the step its turn, and answers
/// that there is more to do.
#[test]
fn test_a_loop_that_never_parks_hands_the_round_back() {
    let _guard = serialize();
    const TURNS: usize = PASSES_PER_ROUND * 3;
    let (handle, frame) = looping_machine(TURNS);
    assert!(run_one_round(), "the loop still has turns to make");
    // SAFETY: the machine is not done, so its frame is live.
    let turns_left = unsafe { *frame.add(1) };
    assert_eq!(turns_left, (TURNS - PASSES_PER_ROUND) as i64);
    // SAFETY: the handle just created on this thread.
    assert_eq!(unsafe { axle_coro_await(handle) }, LOOP_RESULT);
}
