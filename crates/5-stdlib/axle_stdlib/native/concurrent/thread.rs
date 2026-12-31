//! `Thread` — the OS-thread handle class's instance surface.
//!
//! A `Thread`'s handle is a key in this thread's task table, not the boxed
//! value a stdlib handle class points at, so this shim forwards straight to
//! the runtime's own entries rather than going through `handles`. `Thread::run(f, args…)`
//! and `Thread::create(f, args…)` are compiler-intrinsic and lower to the
//! shared `Spawn` node; what arrives here is the instance `run()` that starts
//! a created thread.

use axle_runtime::{coro, thread};
use axle_stdlib_macros::axle_native;

/// Wait for the thread to finish, re-raising any exception its body
/// captured. Raises `IllegalStateException` when the handle is unknown, was
/// already joined, was created and never run, or names a handle of the other
/// backing — the loud arm, never a fabricated success, and the one class the
/// surface declares; the body's own class reaches the caller undeclared.
#[axle_native]
fn __axle_stdlib_concurrent_Thread_join(handle: i64) {
    // SAFETY: `handle` is a `i64` taken from an earlier `Thread::run` on this
    // thread; the runtime reads it as a table key and raises rather than
    // returning when it names no entry the call may consume.
    unsafe { thread::axle_thread_await(handle) };
}

/// `join`'s suspend form, awaited by a machine in its place.
#[axle_native]
fn __axle_stdlib_concurrent_Thread___pollJoin(handle: i64) -> i64 {
    coro::register_join(handle)
}

/// Start the thread `Thread::create` prepared. Raises `IllegalStateException`
/// when it was started already or the handle names no created thread.
#[axle_native]
fn __axle_stdlib_concurrent_Thread_run(handle: i64) {
    thread::start_created_thread(handle);
}

/// The end of a handle nobody joined: a started thread runs on alone, one that never
/// started gives its arguments back. Nothing on a handle already joined.
#[axle_native]
fn __axle_stdlib_concurrent_Thread___release(handle: i64) {
    thread::give_up_thread(handle);
}

/// `true` while the thread's body is still running. A load of the published
/// flag — never a syscall — and never consuming: the handle stays joinable.
/// An unknown or already-joined handle answers `false`, which is a liveness
/// answer and not an error.
#[axle_native]
fn __axle_stdlib_concurrent_Thread_isAlive(handle: i64) -> bool {
    // SAFETY: read-only over this thread's task table; any `i64` is
    // acceptable input.
    unsafe { thread::axle_task_is_alive(handle) }
}
