//! Coroutine (async state-machine) runtime — the event loop.
//!
//! ## Surface
//!
//! ```text
//!   axle_coro_create(resume, frame, size, str_offs, n) -> i64  register a machine
//!   axle_coro_await(handle)                -> i64   drive the LOOP until done
//!   axle_future_is_done(handle)            -> bool  non-driving readiness peek
//!   axle_future_wait_for(handle, ms)       -> bool  drive with a deadline
//!   axle_future_cancel(handle)             -> void  drop an unfinished future
//!   axle_timer_create(ms)                  -> i64   a Future<void> timer
//! ```
//!
//! ## The scheduler
//!
//! `axle_coro_await` is a cooperative **event loop** on the awaiting
//! thread: every registered coroutine — not just the awaited one — is
//! resumed round-robin, each running to its next suspension point and
//! returning immediately (the codegen re-entry guard yields a machine
//! whose dependency is still pending), so N machines interleave on ONE
//! thread. A finished machine becomes a `Done` entry (result, or its
//! in-flight exception re-raised on consume); when a full round makes no
//! progress the loop parks to the nearest timer deadline. Exceptions
//! propagate because bodies run on the awaiting thread: a throw lands in
//! this thread's slot, the scheduler captures it (`take` + class id) into
//! the `Done` entry, and the consuming `await` re-stashes it via
//! `__axle_throw`. (A native raise's *message* lives in a per-thread
//! placeholder, overwritten if another native throw fires between capture
//! and consume — the class id survives; heap Axle exceptions have no such
//! caveat.)
//!
//! Frame ownership: transfers to the task table at `create`; freed
//! exactly once (completion, exception, or cancel). On every such path the
//! frame's owned `AxleString` fields are freed first (the codegen offset
//! descriptor passed to `axle_coro_create`), so an owned string built in an
//! `async fn` is never leaked. Other heap values owned by a *cancelled*
//! frame's fields are still not destructed (MVP cancellation limitation).

use std::time::{Duration, Instant};

use axle_common::lang::exception_name as exception_class_name;

use crate::thread::{next_handle, tasks, TaskEntry};

use crate::coro_scheduler::{park_idle, park_idle_until, run_one_round};

/// Settling an already-complete value lives beside the other settle
/// transitions in [`crate::coro_scheduler`]; re-exported here so the
/// stdlib reaches it on the same `coro::` path as the other `register_*`.
pub use crate::coro_scheduler::register_ready;

/// Idle-park tick when the only pending dependencies are OS threads
/// (joins have no readiness event the loop can subscribe to yet).
pub(crate) const THREAD_POLL_TICK: Duration = Duration::from_micros(200);

/// One registered coroutine: the state-machine resume function and
/// the heap frame it advances through.
pub(crate) struct CoroTask {
    /// `i64 (*mut u8)` state-machine function emitted by codegen.
    pub(crate) resume: extern "C" fn(*mut u8) -> i64,
    /// Heap frame (word 0 = `__state`). Owned by the table.
    pub(crate) frame: *mut u8,
    /// Byte size of the frame, for the paired free.
    pub(crate) frame_size: i64,
    /// Codegen descriptor (rodata): byte-offsets + count of the frame's
    /// owned `AxleString` fields, freed by
    /// [`crate::thread::teardown_coro_frame`] so they don't leak.
    pub(crate) owned_str_offsets: *const i64,
    pub(crate) owned_str_count: i64,
    /// Re-entrancy guard: a machine being resumed (it may re-enter the
    /// scheduler awaiting inner futures) must not be resumed again.
    pub(crate) running: bool,
    /// Dependency this machine is parked on (the handle its last re-entry
    /// guard found not done); the scheduler skips it until that handle is
    /// ready. `None` = runnable. Inferred from [`axle_future_is_done`]
    /// (see `RESUMING` / `PARK_DEP`).
    pub(crate) blocked_on: Option<i64>,
}

thread_local! {
    /// Handle of the coroutine the scheduler is currently resuming
    /// (`0` = none). Lets [`axle_future_is_done`] attribute a
    /// `false` re-entry-guard check to the right machine.
    pub(crate) static RESUMING: std::cell::Cell<i64> = const { std::cell::Cell::new(0) };
    /// The handle the in-flight resume last found *not* done at a
    /// re-entry guard — the dependency to park it on. Reset by the
    /// scheduler before each resume, read after.
    pub(crate) static PARK_DEP: std::cell::Cell<i64> = const { std::cell::Cell::new(0) };
}

/// A captured in-flight exception, carried from the throwing
/// machine's completion to its awaiter's consumption.
pub(crate) struct StashedException {
    pub(crate) ptr: *mut u8,
    pub(crate) class_id: u32,
}

// SAFETY: the task table hands each `CoroTask` to exactly one consumer —
// the thread that resumes it — and never aliases the raw `frame` /
// `resume` pointers across threads; they stay valid for the frame's
// lifetime, which the table owns.
unsafe impl Send for CoroTask {}
// SAFETY: a `StashedException`'s `ptr` is moved (never copied) from the
// throwing machine's completion to its single awaiter, so no two threads
// ever hold it at once.
unsafe impl Send for StashedException {}

/// Platform-neutral raw socket handle: a unix fd, a Windows
/// `SOCKET`. The reactor is the only consumer — IO futures obtain
/// theirs through the stdlib's single platform seam
/// (`native/net/async_io.rs::sys`).
#[cfg(unix)]
pub type RawSocketHandle = std::os::fd::RawFd;
/// See the unix alias above.
#[cfg(not(unix))]
pub type RawSocketHandle = u64;

/// What an IO future tells the event loop to wait on while parked.
#[derive(Clone, Copy)]
pub struct PollInterest {
    /// The socket the park should watch for readiness.
    pub socket: RawSocketHandle,
    /// `true` → wait writability (connect / write); `false` →
    /// readability (accept / read).
    pub write: bool,
}

/// A readiness-driven IO operation living in the task table. The
/// event loop calls [`IoPollable::try_complete`] every round (a
/// cheap non-blocking syscall attempt) and `poll(2)`s
/// [`IoPollable::interest`] while parked. Implementations live in
/// the stdlib's async natives — the runtime only schedules.
pub trait IoPollable: Send {
    /// The fd + direction to park on while the op is pending.
    fn interest(&self) -> PollInterest;
    /// Attempt the operation without blocking. `Some(result)` when
    /// finished (an implementation may also raise through the
    /// thread's exception slot and return `Some(0)`); `None` while
    /// the fd isn't ready.
    fn try_complete(&mut self) -> Option<i64>;
}

/// Register an IO future and return its `Future<T>` handle. Plain Rust
/// API for the stdlib's async natives (the trait object can't cross a C
/// boundary).
pub fn register_io(io: Box<dyn IoPollable>) -> i64 {
    let id = next_handle();
    tasks().lock().insert_io(id, io);
    id
}

/// Like [`register_io`] but attempts the op **once, inline**, before
/// inserting: an already-ready socket settles to `Done` immediately (no
/// `poll(2)` round), only a `WouldBlock` falls back to a pending `Io`.
/// Attempting off-table means the loop can never double-drive it —
/// byte-identical to a round-1 attempt (`settle_io` is the transition).
pub fn register_io_eager(io: Box<dyn IoPollable>) -> i64 {
    let id = next_handle();
    let entry = crate::coro_scheduler::settle_io(io);
    tasks().lock().insert_settled(id, entry);
    id
}

/// What a blocking offload produced. Errors carry the exception
/// class + message so the consuming thread can raise them — the
/// offload thread's own exception slot dies with its TLS.
pub struct OffloadOutcome {
    pub result: i64,
    pub error: Option<(String, String)>,
}

impl OffloadOutcome {
    pub fn ok(result: i64) -> Self {
        Self {
            result,
            error: None,
        }
    }

    pub fn err(class: &str, message: String) -> Self {
        Self {
            result: 0,
            error: Some((class.to_string(), message)),
        }
    }
}

/// Offload a blocking operation (file read, DNS lookup, HTTP
/// round-trip) onto its own thread and return an awaitable handle —
/// the libuv-style pool side of the loop. Unlike a user `spawn`
/// Task, the result is consumed with `await`.
pub fn register_offload(work: impl FnOnce() -> OffloadOutcome + Send + 'static) -> i64 {
    let id = next_handle();
    let jh = std::thread::spawn(work);
    tasks().lock().insert_plain(id, TaskEntry::Offload(jh));
    id
}

/// Register a coroutine and return its `Future<T>` handle. Lazy in
/// the sense that nothing runs until SOME await enters the event
/// loop — once it does, every registered machine advances.
///
/// # Safety
///
/// `resume` must be a valid state-machine function for the lifetime
/// of the handle; `frame` must point at an `axle_spawn_args_alloc`
/// allocation of `frame_size` bytes whose word 0 is the state field.
/// Ownership of the frame transfers to the runtime.
#[no_mangle]
pub unsafe extern "C" fn axle_coro_create(
    resume: extern "C" fn(*mut u8) -> i64,
    frame: *mut u8,
    frame_size: i64,
    owned_str_offsets: *const i64,
    owned_str_count: i64,
) -> i64 {
    let id = next_handle();
    tasks().lock().insert_coro(
        id,
        CoroTask {
            resume,
            frame,
            frame_size,
            owned_str_offsets,
            owned_str_count,
            running: false,
            blocked_on: None,
        },
    );
    id
}

/// Register a timer future (`Future<void>` resolving after `ms`
/// milliseconds). The event loop parks until the nearest deadline
/// when nothing else is runnable — the base awaitable that lets a
/// thousand machines share one thread.
///
/// # Safety
///
/// No preconditions; `ms <= 0` resolves immediately.
#[no_mangle]
pub unsafe extern "C" fn axle_timer_create(ms: i64) -> i64 {
    let id = next_handle();
    let delay = Duration::from_millis(ms.max(0) as u64);
    tasks().lock().insert_timer(id, Instant::now() + delay);
    id
}

/// Non-driving readiness peek — the re-entry guard codegen plants at
/// every machine suspension point. `true` when consuming the handle
/// would not block: a completed coroutine, an expired timer, or a
/// finished OS thread. A live coroutine answers `false`; the
/// scheduler (not this peek) is what advances it.
///
/// # Safety
///
/// `handle` is read-only here; any i64 is acceptable input.
#[no_mangle]
pub unsafe extern "C" fn axle_future_is_done(handle: i64) -> bool {
    let done = match tasks().lock().get(&handle) {
        Some(TaskEntry::Done { .. }) => true,
        Some(TaskEntry::Timer { deadline }) => Instant::now() >= *deadline,
        Some(TaskEntry::Thread(jh)) => jh.is_finished(),
        Some(TaskEntry::Offload(jh)) => jh.is_finished(),
        // Io advances in the loop's rounds, Coro in its resumes —
        // a peek never drives either.
        Some(TaskEntry::Io(_)) | Some(TaskEntry::Coro(_)) | None => false,
    };
    // A `false` check at a re-entry guard *during a resume* means the
    // resuming machine is about to yield blocked on `handle`. Record it so
    // the scheduler parks the machine on `handle` rather than re-resuming
    // it each round while the dependency is still pending. Harmless outside
    // a resume (`RESUMING` is 0 for the `wait_for` / sync-`await` peeks).
    if !done && RESUMING.with(|r| r.get()) != 0 {
        PARK_DEP.with(|d| d.set(handle));
    }
    done
}

/// Drive the event loop until `handle` resolves and return its
/// widened result. One-shot; wrong-verb (thread) and consumed
/// handles raise `IllegalStateException`.
///
/// # Safety
///
/// `handle` must come from [`axle_coro_create`] / [`axle_timer_create`].
#[no_mangle]
pub unsafe extern "C" fn axle_coro_await(handle: i64) -> i64 {
    loop {
        match try_consume(handle) {
            Consume::Value(v) => return v,
            Consume::WrongVerb => {
                crate::marshal::raise(
                    exception_class_name::ILLEGAL_STATE,
                    "axle_coro_await: handle is a thread Task — use `.join()`, not `await`",
                );
                return 0;
            }
            Consume::Missing => {
                crate::marshal::raise(
                    exception_class_name::ILLEGAL_STATE,
                    "axle_coro_await: unknown or already-awaited handle",
                );
                return 0;
            }
            Consume::Pending => {}
        }
        if !run_one_round() {
            park_idle();
        }
    }
}

/// Drive the event loop until `handle` resolves or `ms` milliseconds
/// elapse. `true` = resolved (a subsequent `axle_coro_await` returns
/// instantly); `false` = deadline hit, handle untouched.
///
/// # Safety
///
/// Same contract as [`axle_coro_await`].
#[no_mangle]
pub unsafe extern "C" fn axle_future_wait_for(handle: i64, ms: i64) -> bool {
    let deadline = Instant::now() + Duration::from_millis(ms.max(0) as u64);
    loop {
        if axle_future_is_done(handle) {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        if !run_one_round() {
            park_idle_until(deadline);
        }
    }
}

/// Drop an unfinished future: the entry is removed and a coroutine's
/// frame shell is freed (field contents are not destructed — the
/// documented cancellation limitation). Consuming the handle
/// afterwards raises like any double-consume. No-op on a missing
/// handle.
///
/// # Safety
///
/// `handle` must not be a coroutine currently being resumed (the
/// emitted timeout sequence only cancels handles the loop reported
/// pending, which excludes running ones on this thread).
#[no_mangle]
pub unsafe extern "C" fn axle_future_cancel(handle: i64) {
    // One lock acquisition for the whole decision so a handle is never
    // momentarily absent from the table (a concurrent consume would see a
    // spurious "unknown handle"). A coroutine being resumed right now owns
    // its frame for the duration of that resume — leave it in place so the
    // scheduler, not the cancel, frees the frame exactly once.
    let mut table = tasks().lock();
    if matches!(table.get(&handle), Some(TaskEntry::Coro(c)) if c.running) {
        return;
    }
    match table.remove(&handle) {
        Some(TaskEntry::Coro(c)) => {
            crate::thread::teardown_coro_frame(
                c.frame,
                c.frame_size,
                c.owned_str_offsets,
                c.owned_str_count,
            );
        }
        // A thread cannot be cancelled — put it back untouched.
        Some(TaskEntry::Thread(jh)) => {
            table.insert_plain(handle, TaskEntry::Thread(jh));
        }
        // A `Done`-with-exception marker is a plain payload (the exception
        // object is owned elsewhere); a dropped `Io` releases its resources
        // through its own `Drop`; a detached offload runs to completion
        // with nobody to consume it.
        _ => {}
    }
}

/// Outcome of one consumption attempt on a handle.
enum Consume {
    Value(i64),
    Pending,
    Missing,
    WrongVerb,
}

/// Consume `handle` if it is ready: a `Done` coroutine yields its
/// result (re-stashing a captured exception so the awaiter's
/// post-call poll fires), an expired timer yields 0.
fn try_consume(handle: i64) -> Consume {
    let mut map = tasks().lock();
    match map.get(&handle) {
        Some(TaskEntry::Done { .. }) => {
            let Some(TaskEntry::Done { result, exception }) = map.remove(&handle) else {
                return Consume::Missing;
            };
            drop(map);
            if let Some(exc) = exception {
                // SAFETY: re-stash on the consuming thread — the
                // pointer either targets the per-thread native
                // placeholder or a heap exception object, both alive
                // for the throw→catch window.
                unsafe { crate::exception::__axle_throw(exc.ptr, exc.class_id) };
                return Consume::Value(0);
            }
            Consume::Value(result)
        }
        Some(TaskEntry::Timer { deadline }) => {
            if Instant::now() >= *deadline {
                map.remove(&handle);
                Consume::Value(0)
            } else {
                Consume::Pending
            }
        }
        Some(TaskEntry::Offload(jh)) => {
            if !jh.is_finished() {
                return Consume::Pending;
            }
            let Some(TaskEntry::Offload(jh)) = map.remove(&handle) else {
                return Consume::Missing;
            };
            drop(map);
            // The worker is finished — join returns immediately.
            match jh.join() {
                Ok(outcome) => {
                    if let Some((class, message)) = outcome.error {
                        crate::marshal::raise(&class, &message);
                        return Consume::Value(0);
                    }
                    Consume::Value(outcome.result)
                }
                Err(_) => {
                    crate::marshal::raise(
                        exception_class_name::ILLEGAL_STATE,
                        "async offload worker panicked",
                    );
                    Consume::Value(0)
                }
            }
        }
        Some(TaskEntry::Io(_)) | Some(TaskEntry::Coro(_)) => Consume::Pending,
        Some(TaskEntry::Thread(_)) => Consume::WrongVerb,
        None => Consume::Missing,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::thread::axle_spawn_args_alloc;
    use axle_common::abi::{ASYNC_STATE_DONE, ASYNC_STATE_START};

    /// Two-state machine with the re-entry guard shape: state 0
    /// stores a dependency handle in word 2 and suspends; state 1
    /// yields (returns without transitioning) until the dependency
    /// is done, then finishes with 42.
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
                        return 0; // yield — guard says pending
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
        unsafe {
            // dep is itself a coroutine — only the event loop can
            // advance it while the outer machine yields on its guard.
            let dep = axle_coro_create(one_state_resume, fresh_frame(1), 8, std::ptr::null(), 0);
            let frame = fresh_frame(3);
            *(frame as *mut i64).add(2) = dep;
            let outer = axle_coro_create(guarded_resume, frame, 24, std::ptr::null(), 0);
            assert_eq!(axle_coro_await(outer), 42);
        }
    }

    #[test]
    fn test_timer_resolves_and_loop_parks_until_deadline() {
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
        unsafe {
            let started = Instant::now();
            let handles: Vec<i64> = (0..1000).map(|_| axle_timer_create(20)).collect();
            for h in handles {
                assert_eq!(axle_coro_await(h), 0);
            }
            // Sequential 1000×20ms would be 20s; concurrent is ~20ms.
            assert!(started.elapsed() < Duration::from_secs(2));
        }
    }

    #[test]
    fn test_wait_for_deadline_then_cancel() {
        unsafe {
            let t = axle_timer_create(10_000);
            assert!(!axle_future_wait_for(t, 10));
            axle_future_cancel(t);
            // Consumed by the cancel: a later await raises.
            assert_eq!(axle_coro_await(t), 0);
            assert!(crate::exception::axle_has_exception());
            crate::exception::axle_take_exception();
        }
    }

    #[test]
    fn test_wait_for_resolves_within_deadline() {
        unsafe {
            let t = axle_timer_create(5);
            assert!(axle_future_wait_for(t, 1000));
            assert_eq!(axle_coro_await(t), 0);
        }
    }

    #[test]
    fn test_completed_with_exception_restashes_on_consume() {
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
            let h = axle_coro_create(throwing, fresh_frame(1), 8, std::ptr::null(), 0);
            assert_eq!(axle_coro_await(h), 0);
            assert!(crate::exception::axle_has_exception());
            crate::exception::axle_take_exception();
        }
    }

    #[test]
    fn test_wrong_verb_both_directions_preserve_the_entry() {
        extern "C" fn worker(_: *mut u8) -> i64 {
            5
        }
        unsafe {
            let t = crate::thread::axle_thread_spawn(worker, std::ptr::null_mut());
            assert_eq!(axle_coro_await(t), 0);
            assert!(crate::exception::axle_has_exception());
            crate::exception::axle_take_exception();
            assert_eq!(crate::thread::axle_thread_await(t), 5);

            let c = axle_coro_create(one_state_resume, fresh_frame(1), 8, std::ptr::null(), 0);
            assert_eq!(crate::thread::axle_thread_await(c), 0);
            assert!(crate::exception::axle_has_exception());
            crate::exception::axle_take_exception();
            assert_eq!(axle_coro_await(c), 1);
        }
    }

    #[test]
    fn test_double_await_raises_illegal_state() {
        unsafe {
            let c = axle_coro_create(one_state_resume, fresh_frame(1), 8, std::ptr::null(), 0);
            assert_eq!(axle_coro_await(c), 1);
            assert_eq!(axle_coro_await(c), 0);
            assert!(crate::exception::axle_has_exception());
            crate::exception::axle_take_exception();
        }
    }

    #[test]
    fn test_io_pollable_completes_through_the_loop() {
        struct TwoStep(u32);
        impl IoPollable for TwoStep {
            fn interest(&self) -> PollInterest {
                PollInterest {
                    socket: 0,
                    write: false,
                }
            }
            fn try_complete(&mut self) -> Option<i64> {
                self.0 += 1;
                if self.0 >= 2 {
                    Some(99)
                } else {
                    None
                }
            }
        }
        unsafe {
            let h = register_io(Box::new(TwoStep(0)));
            assert!(!axle_future_is_done(h));
            assert_eq!(axle_coro_await(h), 99);
        }
    }

    #[test]
    fn test_offload_is_awaited_not_joined() {
        unsafe {
            let h = register_offload(|| OffloadOutcome::ok(123));
            assert_eq!(axle_coro_await(h), 123);

            let h2 = register_offload(|| OffloadOutcome::ok(5));
            // The thread world's verb is rejected on an offload.
            assert_eq!(crate::thread::axle_thread_await(h2), 0);
            assert!(crate::exception::axle_has_exception());
            crate::exception::axle_take_exception();
            assert_eq!(axle_coro_await(h2), 5);
        }
    }

    #[test]
    fn test_is_done_never_drives_a_live_coroutine() {
        unsafe {
            let h = axle_coro_create(one_state_resume, fresh_frame(1), 8, std::ptr::null(), 0);
            assert!(!axle_future_is_done(h));
            assert_eq!(axle_coro_await(h), 1);
        }
    }
}
