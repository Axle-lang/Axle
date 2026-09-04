//! `Thread` and `ThreadPoolExecutor`.
//!
//! Both are stubs for the Runnable-callback ABI which isn't wired
//! yet: an Axle closure would need to reach a Rust trampoline,
//! which requires closure conversion + a runtime scheduler. Users
//! should prefer the built-in `spawn fn(args)` / `await future`
//! primitives.

#![allow(clippy::not_unsafe_ptr_arg_deref)]

use std::thread::{self, JoinHandle};

use axle_runtime::marshal::{AxleException, AxleString};
use axle_runtime::sync::Mutex;
use axle_stdlib_macros::axle_native;

use crate::native::errors::{AxleError, AxleResult};
use crate::native::handles;

/// Handle to a spawned thread
pub type ThreadHandle = JoinHandle<()>;

/// A thread of execution
pub struct Thread {
    handle: Option<ThreadHandle>,
    name: String,
    started: bool,
}

impl Thread {
    /// Create a new thread with a name
    pub fn new(name: &str) -> Self {
        Self {
            handle: None,
            name: name.to_string(),
            started: false,
        }
    }

    /// Start the thread with a closure
    pub fn start<F>(mut self, f: F) -> AxleResult<()>
    where
        F: FnOnce() + Send + 'static,
    {
        self.started = true;
        let name = self.name.clone();
        self.handle = Some(
            thread::Builder::new()
                .name(name)
                .spawn(f)
                .map_err(|e| AxleError::Threading(e.to_string()))?,
        );
        Ok(())
    }

    /// Wait for thread completion
    pub fn join(mut self) -> AxleResult<()> {
        if let Some(handle) = self.handle.take() {
            handle
                .join()
                .map_err(|_| AxleError::Threading("Thread panic".to_string()))?;
        }
        Ok(())
    }

    /// Get thread name
    pub fn get_name(&self) -> &str {
        &self.name
    }

    /// Check if thread is alive
    pub fn is_alive(&self) -> bool {
        self.started && self.handle.is_some()
    }
}

/// Thread pool executor
pub struct ThreadPoolExecutor {
    threads: Vec<ThreadHandle>,
}

impl ThreadPoolExecutor {
    /// Create a new thread pool with core threads
    pub fn new(core_threads: usize, _max_threads: usize) -> Self {
        Self {
            threads: Vec::with_capacity(core_threads),
        }
    }

    /// Submit a task to the pool
    pub fn execute<F>(&mut self, f: F) -> AxleResult<()>
    where
        F: FnOnce() + Send + 'static,
    {
        let handle = thread::spawn(f);
        self.threads.push(handle);
        Ok(())
    }

    /// Shutdown the pool and wait for all tasks
    pub fn shutdown(&mut self) -> AxleResult<()> {
        for handle in self.threads.drain(..) {
            handle
                .join()
                .map_err(|_| AxleError::Threading("Worker panic".to_string()))?;
        }
        Ok(())
    }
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
    let _ =
        handles::with::<Mutex<ThreadPoolExecutor>, AxleResult<()>>(handle, |m| m.lock().shutdown());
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_thread_creation_records_name() {
        let thread = Thread::new("test-thread");
        assert_eq!(thread.get_name(), "test-thread");
    }

    #[test]
    fn test_thread_is_not_alive_before_start() {
        let thread = Thread::new("idle");
        assert!(
            !thread.is_alive(),
            "a new Thread must not report is_alive() before start()"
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
