//! `Thread` and `ThreadPoolExecutor`.
//!
//! Both are stubs, and stubs all the way down. The Runnable-callback ABI is
//! not wired — an Axle closure would have to reach a Rust trampoline, which
//! needs closure conversion and a scheduler — so every method that would
//! *run* something raises `UnsupportedOperationException`. Users reach real OS
//! threads through the `spawn fn(args)` / `await future` built-ins.
//!
//! **Nothing here spawns, and nothing here holds a join handle.** An earlier
//! shape carried both — `std::thread::Builder::spawn` behind `Thread::start`,
//! `thread::spawn` behind `ThreadPoolExecutor::execute` — reachable from no
//! entry point, since the natives that would call them raise instead. What
//! that unreachable half did do is name `std::thread`, and naming it links
//! `std`'s codegen unit into every compiled program (`.claude/roadmap/perf.md`
//! §6.9). It bought nothing and cost that. The missing ABI is a ledger entry,
//! not an implementation kept warm here.

#![allow(clippy::not_unsafe_ptr_arg_deref)]

use axle_runtime::marshal::{AxleException, AxleString};
use axle_runtime::sync::Mutex;
use axle_stdlib_macros::axle_native;

use crate::native::handles;

/// A named thread that has never run.
///
/// The name is the whole of it, because the name is the whole of what the
/// surface can answer: `start()` raises, so there is no thread to hold and
/// nothing for `isAlive` to consult.
pub struct Thread {
    name: String,
}

impl Thread {
    /// Create a new thread with a name
    pub fn new(name: &str) -> Self {
        Self {
            name: name.to_string(),
        }
    }

    /// Get thread name
    pub fn get_name(&self) -> &str {
        &self.name
    }

    /// Whether the thread is running, which it never is.
    ///
    /// Not a placeholder for a field that went missing: `start()` raises, so
    /// no thread was ever created and `false` is the true answer rather than a
    /// default.
    pub fn is_alive(&self) -> bool {
        false
    }
}

/// A pool that holds no workers.
///
/// `execute()` raises, so nothing is ever submitted and there is nothing to
/// keep. The two sizes are accepted and dropped for the same reason the type
/// exists at all: the Axle-side class is declared, and a constructor that
/// refused its own arguments would be a different refusal from the one the
/// surface documents.
pub struct ThreadPoolExecutor;

impl ThreadPoolExecutor {
    /// Create a new thread pool with core threads
    pub fn new(_core_threads: usize, _max_threads: usize) -> Self {
        Self
    }

    /// Shut the pool down — which is nothing to do, and says so.
    pub fn shutdown(&mut self) {}
}

// ============================================================================
// FFI — Thread
// ============================================================================

#[axle_native]
fn __axle_stdlib_concurrent_Thread_new(name: AxleString) -> i64 {
    handles::register_locked(Thread::new(name.as_str()))
}

#[axle_native]
fn __axle_stdlib_concurrent_Thread_start(_handle: i64, _err: *mut AxleException) {
    // Honest stub. The Runnable callback ABI — routing an Axle
    // closure through a Rust trampoline (closure boxing + an
    // `extern "C" fn(handle) -> i64` dispatch table) — is not
    // implemented, so `start()` raises `UnsupportedOperationException`
    // rather than silently returning as if a thread had run. Users
    // should reach for the built-in `spawn fn(args)` / `await future`
    // primitives, which run on real OS threads and share state
    // through handle-based stdlib classes (AtomicI32, channels,
    // …) — see `tests/samples/compile_pass/concurrency/`.
    AxleException::raise(
        axle_common::lang::exception_name::UNSUPPORTED_OPERATION,
        "Thread.start(): the Runnable callback ABI is not implemented — use the `spawn fn()` built-in for real OS threads",
    );
}

#[axle_native]
fn __axle_stdlib_concurrent_Thread_join(_handle: i64, _err: *mut AxleException) -> bool {
    AxleException::raise(
        axle_common::lang::exception_name::UNSUPPORTED_OPERATION,
        "Thread.join(): Thread.start is not implemented — nothing to join. Use `await spawn fn()`.",
    );
    true
}

#[axle_native]
fn __axle_stdlib_concurrent_Thread_joinWithTimeout(
    _handle: i64,
    _millis: i64,
    _err: *mut AxleException,
) -> bool {
    AxleException::raise(
        axle_common::lang::exception_name::UNSUPPORTED_OPERATION,
        "Thread.joinWithTimeout(): Thread.start is not implemented — nothing to join. Use `await spawn fn()`.",
    );
    true
}

#[axle_native]
fn __axle_stdlib_concurrent_Thread_getName(handle: i64) -> AxleString {
    handles::with_string::<Mutex<Thread>>(handle, |t| t.lock().get_name().to_string())
}

#[axle_native]
fn __axle_stdlib_concurrent_Thread_isAlive(handle: i64) -> bool {
    handles::with_locked::<Thread, bool>(handle, false, |t| t.is_alive())
}

#[axle_native]
fn __axle_stdlib_concurrent_Thread_getId(handle: i64) -> i64 {
    handle
}

#[axle_native]
fn __axle_stdlib_concurrent_Thread_isDaemon(_handle: i64) -> bool {
    AxleException::raise(
        axle_common::lang::exception_name::UNSUPPORTED_OPERATION,
        "Thread.isDaemon(): no started thread (Thread.start is not implemented).",
    );
    false
}

#[axle_native]
fn __axle_stdlib_concurrent_Thread_setDaemon(_handle: i64, _daemon: bool) {
    AxleException::raise(
        axle_common::lang::exception_name::UNSUPPORTED_OPERATION,
        "Thread.setDaemon(): no started thread (Thread.start is not implemented).",
    );
}

// ============================================================================
// FFI — ThreadPoolExecutor
// ============================================================================

#[axle_native]
fn __axle_stdlib_concurrent_ThreadPoolExecutor_new(core: i32, max: i32) -> i64 {
    handles::register_locked(ThreadPoolExecutor::new(
        core.max(0) as usize,
        max.max(0) as usize,
    ))
}

#[axle_native]
fn __axle_stdlib_concurrent_ThreadPoolExecutor_execute(
    _handle: i64,
    _task_handle: i64,
    _err: *mut AxleException,
) {
    // Same honest-stub status as `Thread.start` — a real impl needs
    // the Runnable callback ABI. Raises `UnsupportedOperationException`
    // instead of silently dropping the task. Recommendation: use the
    // `spawn` / `await` built-ins plus a `channels`-based work queue.
    AxleException::raise(
        axle_common::lang::exception_name::UNSUPPORTED_OPERATION,
        "ThreadPoolExecutor.execute(): the Runnable callback ABI is not implemented — use the `spawn fn()` built-in for real OS threads",
    );
}

#[axle_native]
fn __axle_stdlib_concurrent_ThreadPoolExecutor_shutdown(handle: i64) {
    handles::with::<Mutex<ThreadPoolExecutor>, ()>(handle, |m| m.lock().shutdown());
}

#[axle_native]
fn __axle_stdlib_concurrent_ThreadPoolExecutor_waitForTermination(
    _handle: i64,
    _err: *mut AxleException,
) -> bool {
    AxleException::raise(
        axle_common::lang::exception_name::UNSUPPORTED_OPERATION,
        "ThreadPoolExecutor.waitForTermination(): execute() is not implemented.",
    );
    true
}

#[axle_native]
fn __axle_stdlib_concurrent_ThreadPoolExecutor_waitForTerminationWithTimeout(
    _handle: i64,
    _millis: i64,
    _err: *mut AxleException,
) -> bool {
    AxleException::raise(
        axle_common::lang::exception_name::UNSUPPORTED_OPERATION,
        "ThreadPoolExecutor.waitForTerminationWithTimeout(): execute() is not implemented.",
    );
    true
}

#[axle_native]
fn __axle_stdlib_concurrent_Thread___release(handle: i64) {
    handles::release::<Mutex<Thread>>(handle);
}

#[axle_native]
fn __axle_stdlib_concurrent_ThreadPoolExecutor___release(handle: i64) {
    handles::release::<Mutex<ThreadPoolExecutor>>(handle);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_thread_creation_records_name() {
        let thread = Thread::new("test-thread");
        assert_eq!(thread.get_name(), "test-thread");
    }

    /// `isAlive` is `false` for every `Thread`, because `start()` raises and
    /// none is ever running. The test guards the *claim*, not a field: an
    /// implementation that started reporting `true` would be promising a
    /// thread the surface cannot create.
    #[test]
    fn test_thread_is_never_alive() {
        let thread = Thread::new("idle");
        assert!(
            !thread.is_alive(),
            "no Thread runs, so none may report is_alive()"
        );
    }

    /// `Thread_isAlive` reads through `with_locked::<Thread, bool>`, which
    /// internally calls `with_mut::<Thread>` → casts the handle to
    /// `*const Mutex<Thread>` (the stored type from `register_locked`).
    /// This test verifies that the FFI accessor returns `false` for an
    /// un-started thread — confirming the type is interpreted correctly.
    #[test]
    fn test_ffi_thread_is_alive_returns_false_for_idle_thread() {
        let h = crate::native::handles::register_locked(Thread::new("ffi-idle"));
        let alive = __axle_stdlib_concurrent_Thread_isAlive(h);
        assert!(
            !alive,
            "isAlive must be false for a thread that was never started"
        );
        crate::native::handles::release::<Mutex<Thread>>(h);
    }

    /// `Thread_getName` reads through `with_string::<Mutex<Thread>>`. Both
    /// accessors interpret the handle as `*const Mutex<Thread>` — same
    /// layout, equivalent access. This test confirms the name survives
    /// the round-trip through the FFI accessor.
    #[test]
    fn test_ffi_thread_get_name_returns_recorded_name() {
        let h = crate::native::handles::register_locked(Thread::new("my-thread"));
        let name = __axle_stdlib_concurrent_Thread_getName(h);
        assert_eq!(name.as_str(), "my-thread");
        crate::native::handles::release::<Mutex<Thread>>(h);
    }
}
