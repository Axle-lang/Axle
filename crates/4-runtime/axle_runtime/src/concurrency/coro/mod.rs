//! Coroutine (async state-machine) runtime — the event loop.
//!
//! ## Surface
//!
//! ```text
//!   axle_coro_create(resume, frame, size, str_offs, n,
//!                     result_kind, result_dtor)      -> i64  register a machine
//!   axle_coro_await(handle)                -> i64   drive the loop until done
//!   axle_future_is_done(handle)            -> bool  non-driving readiness peek
//!   axle_future_wait_for(handle, ms)       -> bool  drive with a deadline
//!   axle_future_cancel(handle)             -> void  drop an unfinished future
//!   axle_timer_create(ms)                  -> i64   a Future<void> timer
//! ```
//!
//! ## The scheduler
//!
//! `axle_coro_await` is a cooperative **event loop** on the awaiting thread:
//! every registered coroutine is resumed round-robin, each running to its next
//! suspension point (the codegen re-entry guard yields a machine whose
//! dependency is still pending), so N machines interleave on ONE thread. A
//! finished machine becomes a `Done` entry; when a full round makes no
//! progress the loop parks to the nearest timer deadline.
//!
//! Frame ownership transfers to the task table at `create`; freed exactly once
//! (completion, exception, or cancel). On every such path the frame's owned
//! `AxleString` fields are freed first via the codegen offset descriptor passed
//! to `axle_coro_create`, so an owned string built in an `async fn` is never
//! leaked.
//!
//! ## Sub-modules
//!
//! | Module | Contents |
//! |---|---|
//! | [`types`] | `CoroTask`, `StashedException`, `RESUMING`/`PARK_DEP`, `THREAD_POLL_TICK` |
//! | [`io`] | `IoPollable`, `PollInterest`, `RawSocketHandle`, `register_io*` |
//! | [`offload`] | `OffloadOutcome`, `register_offload`, the bounded worker pool |
//! | [`consume`] | `axle_coro_await`, `axle_future_wait_for`, `axle_future_cancel` |
//! | [`join`] | `axle_join_begin` / `_step` / `_take_raw` / `_finish` — the `Async::all` / `await all` suspending collector |

pub(crate) mod consume;
pub(crate) mod io;
pub(crate) mod join;
pub(crate) mod offload;
pub(crate) mod types;

// ── Public re-exports (stdlib + tests reach these on the `coro::` path) ──

pub use io::{register_io, register_io_eager, IoPollable, PollInterest, RawSocketHandle};
pub use offload::{has_pending, pool_is_started, register_offload, OffloadOutcome};
pub use types::{CoroTask, StashedException, PARK_DEP, RESUMING, THREAD_POLL_TICK};

/// Internal to the runtime (unlike the rest of this re-export block, which is
/// part of the stdlib-facing surface): `crate::task_table::TaskEntry::Offload`
/// needs to name this type from outside the `coro` module.
pub(crate) use offload::OffloadSlot;

/// Re-export from the scheduler so the stdlib reaches it on `coro::register_ready`.
pub use crate::coro_scheduler::register_ready;

// ── Consumption verbs (extern "C" — linked by codegen) ──
pub use consume::{axle_coro_await, axle_future_cancel, axle_future_wait_for};
pub use join::{axle_join_begin, axle_join_finish, axle_join_step, axle_join_take_raw};

use axle_common::abi::{
    ASYNC_RESULT_DROP_OWNED, ASYNC_RESULT_DROP_SHARED, ASYNC_RESULT_DROP_STRING,
};
use axle_common::lang::exception_name as exception_class_name;

use crate::os_time::Monotonic;
use crate::task_table::TaskEntry;
use crate::thread::{file_into_tasks, next_handle, with_tasks};

/// Register a coroutine and return its `Future<T>` handle. Lazy: nothing runs
/// until some `await` enters the event loop — once it does, every registered
/// machine advances.
///
/// `result_kind` is one of the `axle_common::abi::ASYNC_RESULT_DROP_*`
/// discriminants codegen stamps from the async fn's logical return type
/// (`coro_create.rs::result_drop_descriptor`); `result_dtor` is the resolved
/// class destructor for the `SHARED`/`OWNED` kinds (null when the class has
/// none, or the kind doesn't use one). Together they become the [`ResultDrop`]
/// [`axle_future_cancel`] runs on a resolved-but-uncancelled result — see
/// [`crate::coro::types::ResultDrop`].
///
/// # Safety
///
/// `resume` must be a valid state-machine function for the lifetime of the
/// handle; `frame` must point at a [`crate::spawn_args::axle_spawn_args_alloc`]
/// allocation of `frame_size` bytes whose word 0 is the state field.
/// Ownership of the frame transfers to the runtime. `result_dtor`, when
/// non-null, must be a valid `extern "C" fn(*mut u8)` for the process
/// lifetime — codegen only ever passes a resolved class `__dtor` or null.
#[no_mangle]
pub unsafe extern "C" fn axle_coro_create(
    resume: extern "C" fn(*mut u8) -> i64,
    frame: *mut u8,
    frame_size: i64,
    owned_str_offsets: *const i64,
    owned_str_count: i64,
    result_kind: i64,
    result_dtor: Option<extern "C" fn(*mut u8)>,
) -> i64 {
    // The scheduler reads word 0 of the frame (`*(frame as *const i64)`,
    // the `__state` field) on every resume. That read is only in-bounds
    // when the frame is at least 8 bytes. A frame smaller than the state
    // word is a malformed descriptor: reject it here so the scheduler's
    // word-0 access is always backed by a verified invariant, rather than
    // becoming an out-of-bounds read at resume time. `0` is the
    // "never spawned" sentinel, distinct from any real handle.
    if frame.is_null() || frame_size < 8 {
        crate::marshal::raise(
            exception_class_name::ILLEGAL_STATE,
            "axle_coro_create: coroutine frame is smaller than the state word",
        );
        return 0;
    }
    let result_drop = if result_kind == ASYNC_RESULT_DROP_STRING {
        types::ResultDrop::String
    } else if result_kind == ASYNC_RESULT_DROP_SHARED {
        types::ResultDrop::Shared(result_dtor)
    } else if result_kind == ASYNC_RESULT_DROP_OWNED {
        types::ResultDrop::Owned(result_dtor)
    } else {
        types::ResultDrop::None
    };
    let id = next_handle();
    file_into_tasks(|t| {
        t.insert_coro(
            id,
            CoroTask {
                resume,
                frame,
                frame_size,
                owned_str_offsets,
                owned_str_count,
                result_drop,
                running: false,
                blocked_on: None,
            },
        )
    });
    id
}

/// Register a timer future (`Future<void>` resolving after `ms` milliseconds).
/// The event loop parks until the nearest deadline when nothing else is
/// runnable.
///
/// # Safety
///
/// No preconditions; `ms <= 0` resolves immediately.
#[no_mangle]
pub unsafe extern "C" fn axle_timer_create(ms: i64) -> i64 {
    let id = next_handle();
    file_into_tasks(|t| t.insert_timer(id, saturating_deadline(ms)));
    id
}

/// A deadline `ms` milliseconds from now, clamped at the representable end
/// rather than wrapping past it. `ms` is user-controlled
/// (`Timer.after(hugeValue)`, `wait_for`), so a value near `i64::MAX` must
/// park effectively forever; a wrap would land the deadline in the past and
/// resolve the timer at once, and a panic would unwind across the
/// `extern "C"` boundary (CONV-023). A non-positive delay is already past,
/// which is what makes `ms <= 0` resolve immediately.
pub(crate) fn saturating_deadline(ms: i64) -> Monotonic {
    Monotonic::now().saturating_add_millis(ms.max(0) as u64)
}

/// Non-driving readiness peek — the re-entry guard codegen plants at every
/// machine suspension point. `true` when consuming the handle would not
/// block: a completed coroutine, an expired timer, a finished OS thread, or
/// a published offload outcome. A live coroutine answers `false`; the
/// scheduler (not this peek) advances it.
///
/// # Safety
///
/// `handle` is read-only here; any `i64` is acceptable input.
#[no_mangle]
pub unsafe extern "C" fn axle_future_is_done(handle: i64) -> bool {
    let done = with_tasks(|t| match t.get(&handle) {
        Some(TaskEntry::Done { .. }) => true,
        Some(TaskEntry::Timer { deadline }) => Monotonic::now() >= *deadline,
        Some(TaskEntry::Thread(jh)) => jh.is_finished(),
        Some(TaskEntry::Offload(slot)) => slot.is_finished(),
        // Io advances in the loop's rounds, Coro in its resumes — a peek
        // never drives either.
        Some(TaskEntry::Io(_)) | Some(TaskEntry::Coro(_)) | None => false,
    })
    // A readiness peek with no table answers "not ready": the caller parks
    // and re-checks rather than consuming a handle nothing holds.
    .unwrap_or(false);
    // A `false` check at a re-entry guard *during a resume* means the machine
    // is about to yield blocked on `handle`. Record it so the scheduler parks
    // the machine on `handle` rather than re-resuming it each round.
    // Harmless outside a resume (`RESUMING` is 0 for wait_for / sync-await).
    if !done && RESUMING.with(|r| r.get()) != 0 {
        PARK_DEP.with(|d| d.set(handle));
    }
    done
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spawn_args::axle_spawn_args_alloc;
    use axle_common::abi::{ASYNC_STATE_DONE, ASYNC_STATE_START};
    use std::sync::Mutex;

    /// Serialises every test that drives the process-global task table.
    /// `cargo test` runs a crate's tests in parallel by default, but the
    /// IO-reactor and the scheduler share one global table (`thread::tasks()`),
    /// so a concurrent `advance_io_round` in one test can poll a pollable
    /// registered by another — a low-probability cross-test flake. Each test
    /// holds this lock for its whole body. A poisoned lock (a panicking test
    /// still released the table) is recovered so a single failure does not
    /// cascade into every sibling.
    static TEST_MUTEX: Mutex<()> = Mutex::new(());

    /// Take the serialisation lock for the duration of a reactor test,
    /// recovering the guard even if a prior test poisoned it.
    fn serialize() -> std::sync::MutexGuard<'static, ()> {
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
                    if !axle_future_is_done(*dep) {
                        return 0;
                    }
                    let v = axle_coro_await(*dep);
                    *state = ASYNC_STATE_DONE;
                    41 + v
                }
            }
        }
    }

    extern "C" fn one_state_resume(frame: *mut u8) -> i64 {
        unsafe {
            *(frame as *mut i64) = ASYNC_STATE_DONE;
        }
        1
    }

    fn fresh_frame(words: i64) -> *mut u8 {
        unsafe {
            let f = axle_spawn_args_alloc(words * 8);
            *(f as *mut i64) = ASYNC_STATE_START;
            f
        }
    }

    #[test]
    fn test_scheduler_interleaves_coroutine_dependency() {
        let _guard = serialize();
        unsafe {
            let dep = axle_coro_create(
                one_state_resume,
                fresh_frame(1),
                8,
                std::ptr::null(),
                0,
                0,
                None,
            );
            let frame = fresh_frame(3);
            *(frame as *mut i64).add(2) = dep;
            let outer = axle_coro_create(guarded_resume, frame, 24, std::ptr::null(), 0, 0, None);
            assert_eq!(axle_coro_await(outer), 42);
        }
    }

    #[test]
    fn test_timer_resolves_and_loop_parks_until_deadline() {
        use std::time::Duration;
        let _guard = serialize();
        unsafe {
            let t = axle_timer_create(15);
            let started = std::time::Instant::now();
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
            let started = std::time::Instant::now();
            let handles: Vec<i64> = (0..1000).map(|_| axle_timer_create(20)).collect();
            for h in handles {
                assert_eq!(axle_coro_await(h), 0);
            }
            assert!(started.elapsed() < Duration::from_secs(2));
        }
    }

    #[test]
    fn test_wait_for_deadline_then_cancel() {
        let _guard = serialize();
        unsafe {
            let t = axle_timer_create(10_000);
            assert!(!axle_future_wait_for(t, 10));
            axle_future_cancel(t);
            assert_eq!(axle_coro_await(t), 0);
            assert!(crate::exception::axle_has_exception());
            crate::exception::axle_take_exception();
        }
    }

    #[test]
    fn test_wait_for_resolves_within_deadline() {
        let _guard = serialize();
        unsafe {
            let t = axle_timer_create(5);
            assert!(axle_future_wait_for(t, 1000));
            assert_eq!(axle_coro_await(t), 0);
        }
    }

    #[test]
    fn test_completed_with_exception_restashes_on_consume() {
        let _guard = serialize();
        extern "C" fn throwing(frame: *mut u8) -> i64 {
            unsafe {
                *(frame as *mut i64) = ASYNC_STATE_DONE;
            }
            crate::marshal::raise(
                axle_common::lang::exception_name::ILLEGAL_STATE,
                "boom from machine",
            );
            0
        }
        unsafe {
            let h = axle_coro_create(throwing, fresh_frame(1), 8, std::ptr::null(), 0, 0, None);
            assert_eq!(axle_coro_await(h), 0);
            assert!(crate::exception::axle_has_exception());
            crate::exception::axle_take_exception();
        }
    }

    #[test]
    fn test_wrong_verb_both_directions_preserve_the_entry() {
        let _guard = serialize();
        extern "C" fn worker(_: *mut u8) -> i64 {
            5
        }
        unsafe {
            let t = crate::thread::axle_thread_spawn(worker, std::ptr::null_mut());
            assert_eq!(axle_coro_await(t), 0);
            assert!(crate::exception::axle_has_exception());
            crate::exception::axle_take_exception();
            assert_eq!(crate::thread::axle_thread_await(t), 5);

            let c = axle_coro_create(
                one_state_resume,
                fresh_frame(1),
                8,
                std::ptr::null(),
                0,
                0,
                None,
            );
            assert_eq!(crate::thread::axle_thread_await(c), 0);
            assert!(crate::exception::axle_has_exception());
            crate::exception::axle_take_exception();
            assert_eq!(axle_coro_await(c), 1);
        }
    }

    #[test]
    fn test_double_await_raises_illegal_state() {
        let _guard = serialize();
        unsafe {
            let c = axle_coro_create(
                one_state_resume,
                fresh_frame(1),
                8,
                std::ptr::null(),
                0,
                0,
                None,
            );
            assert_eq!(axle_coro_await(c), 1);
            assert_eq!(axle_coro_await(c), 0);
            assert!(crate::exception::axle_has_exception());
            crate::exception::axle_take_exception();
        }
    }

    #[cfg(unix)]
    #[test]
    fn test_io_pollable_completes_through_the_loop() {
        let _guard = serialize();
        // The mock must wrap a *real* fd the reactor's event queue can watch:
        // a pipe read end kept readable (one byte written, never drained), so
        // each park's `wait` actually fires on it. `try_complete` returns
        // `None` once (a spurious/partial readiness) then `Some(99)`, so the op
        // completes across two loop rounds — the multi-round path. The test
        // owns the pipe fds; the mock only borrows the read end, so nothing
        // closes a fd out from under the reactor before it disarms.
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
            assert!(!axle_future_is_done(h));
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
            assert!(crate::exception::axle_has_exception());
            crate::exception::axle_take_exception();
            assert_eq!(axle_coro_await(h2), 5);
        }
    }

    #[test]
    fn test_coro_create_rejects_undersized_frame() {
        // A frame smaller than the 8-byte state word is malformed: the
        // scheduler would read word 0 out of bounds on resume. `create`
        // must reject it by raising IllegalState and returning the
        // never-spawned sentinel (0), never registering the machine.
        let _guard = serialize();
        unsafe {
            let frame = axle_spawn_args_alloc(8);
            // Declare a sub-word frame_size even though the allocation is
            // larger — the descriptor's size is what the scheduler trusts.
            let h = axle_coro_create(one_state_resume, frame, 4, std::ptr::null(), 0, 0, None);
            assert_eq!(h, 0, "undersized frame must not yield a real handle");
            assert!(crate::exception::axle_has_exception());
            crate::exception::axle_take_exception();
            // Release the test allocation (create did not take ownership).
            crate::spawn_args::axle_spawn_args_free(frame, 8);
        }
    }

    #[test]
    fn test_is_done_never_drives_a_live_coroutine() {
        let _guard = serialize();
        unsafe {
            let h = axle_coro_create(
                one_state_resume,
                fresh_frame(1),
                8,
                std::ptr::null(),
                0,
                0,
                None,
            );
            assert!(!axle_future_is_done(h));
            assert_eq!(axle_coro_await(h), 1);
        }
    }

    #[test]
    fn test_cancel_frees_a_resolved_future_string_result() {
        let _guard = serialize();
        // A resolved `Future<string>` cancelled (not awaited) must free its
        // result buffer, or it leaks. Park a real owned string as a `Done`
        // with `ResultDrop::String`, cancel it, and confirm the entry is
        // removed and a second cancel is a harmless no-op (no double-free —
        // which would abort). A plain `ResultDrop::None` `Done` must NOT
        // touch its `i64` result (it is a plain value there).
        let raw = crate::marshal::AxleString::from_rust("cancel me".to_string()).into_raw_i64();
        let id = crate::thread::next_handle();
        with_tasks(|t| t.insert_done(id, raw, None, types::ResultDrop::String))
            .expect("a live thread always has a task table");
        unsafe { axle_future_cancel(id) };
        assert!(
            with_tasks(|t| t.get(&id).is_none()).expect("a live thread always has a task table"),
            "cancel must remove the Done entry"
        );
        // Second cancel: entry gone → no free, no double-free.
        unsafe { axle_future_cancel(id) };

        // A plain-i64 Done (`ResultDrop::None`) is untouched by cancel.
        let plain = crate::thread::next_handle();
        with_tasks(|t| t.insert_done(plain, 12345, None, types::ResultDrop::None))
            .expect("a live thread always has a task table");
        unsafe { axle_future_cancel(plain) };
        assert!(
            with_tasks(|t| t.get(&plain).is_none()).expect("a live thread always has a task table")
        );
    }

    /// A resolved `Future<Shared<T>>` cancelled (not awaited) must release
    /// its strong reference exactly once, generalising the string case above
    /// to `ResultDrop::Shared`. Verified without reading freed memory: an
    /// extra `axle_refcount_increment` before parking the `Done` entry keeps
    /// the block alive across cancel's single decrement, so the count after
    /// cancel must read back as "one decrement short of the last drop" (the
    /// final manual decrement below returns `1`, the last-strong sentinel) —
    /// which only holds if cancel decremented exactly once. Before this fix
    /// `axle_future_cancel`'s `Done` branch matched nothing for a
    /// non-string result and left the count at 2, so the closing assertion
    /// would see `0` (not last) and fail.
    #[test]
    fn test_cancel_frees_a_resolved_future_shared_result() {
        let _guard = serialize();
        let ptr = crate::refcount::axle_shared_alloc(8);
        assert!(!ptr.is_null());
        crate::refcount::axle_refcount_increment(ptr);
        let id = crate::thread::next_handle();
        with_tasks(|t| t.insert_done(id, ptr as i64, None, types::ResultDrop::Shared(None)))
            .expect("a live thread always has a task table");
        unsafe { axle_future_cancel(id) };
        assert!(
            with_tasks(|t| t.get(&id).is_none()).expect("a live thread always has a task table"),
            "cancel must remove the Done entry"
        );
        // This thread's own extra strong ref (the `axle_refcount_increment`
        // above) is released here; `1` proves this is the LAST strong drop —
        // i.e. cancel's release already consumed the other one.
        assert_eq!(
            crate::refcount::axle_refcount_decrement(ptr),
            1,
            "cancel must have released exactly one strong reference"
        );
        crate::refcount::axle_shared_free(ptr);
    }

    static OWNED_RESULT_DTOR_CALLED: std::sync::atomic::AtomicBool =
        std::sync::atomic::AtomicBool::new(false);

    extern "C" fn owned_result_dtor(_ptr: *mut u8) {
        OWNED_RESULT_DTOR_CALLED.store(true, std::sync::atomic::Ordering::SeqCst);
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
        OWNED_RESULT_DTOR_CALLED.store(false, std::sync::atomic::Ordering::SeqCst);
        // SAFETY: a plain 8-byte allocation, freed by `ResultDrop::Owned`'s
        // `libc::free` inside `axle_future_cancel` below — never touched
        // again after that.
        let ptr = unsafe { libc::malloc(8) };
        assert!(!ptr.is_null());
        let id = crate::thread::next_handle();
        with_tasks(|t| {
            t.insert_done(
                id,
                ptr as i64,
                None,
                types::ResultDrop::Owned(Some(owned_result_dtor)),
            )
        })
        .expect("a live thread always has a task table");
        unsafe { axle_future_cancel(id) };
        assert!(
            with_tasks(|t| t.get(&id).is_none()).expect("a live thread always has a task table"),
            "cancel must remove the Done entry"
        );
        assert!(
            OWNED_RESULT_DTOR_CALLED.load(std::sync::atomic::Ordering::SeqCst),
            "cancel of a resolved Future<T> (owned object) must run the class destructor"
        );
    }

    /// Thread-per-core core guarantee: a SPAWNED OS thread drives its own
    /// event loop to completion — its own thread-local task table + reactor,
    /// lazily created on first async use, independent of the main thread's. If
    /// either the table or the poller were global, the spawned thread would
    /// have no independent loop to park/resume on and this would hang or the
    /// timer would never resolve.
    #[test]
    fn test_spawned_thread_drives_its_own_event_loop() {
        let _guard = serialize();
        let joined = std::thread::spawn(|| {
            // This thread has never touched the async runtime; its `TASKS`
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
    /// thread's table. A `Done` handle main sees as done is *absent* from
    /// another thread's table → observed as not-done (unknown), never the wrong
    /// entry or a data race. This is the runtime backstop behind E0729's
    /// compile-time ban on a `Task`/`Future` handle crossing a `spawn`.
    #[test]
    fn test_future_handle_is_thread_local() {
        let _guard = serialize();
        let h = crate::thread::next_handle();
        with_tasks(|t| t.insert_done(h, 42, None, types::ResultDrop::None))
            .expect("a live thread always has a task table");
        // On THIS (main) thread the handle is present and done.
        assert!(
            unsafe { axle_future_is_done(h) },
            "the Done handle must read done on its owning thread"
        );
        // A different thread's table does not contain it → not observable.
        let seen_on_other = std::thread::spawn(move || unsafe { axle_future_is_done(h) })
            .join()
            .expect("peek thread must not panic");
        assert!(
            !seen_on_other,
            "a handle from another thread must be invisible (thread-local table)"
        );
        // Consume on the owning thread so the entry does not linger.
        unsafe { axle_future_cancel(h) };
    }
}
