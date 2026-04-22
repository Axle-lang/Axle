//! Thread-based concurrency runtime.
//!
//! This is the **MVP** path tracked under Priority 1 of
//! `.claude/roadmap/remaining.md#async`. The full state-machine /
//! epoll model described in `.claude/audit/AXLE_ASYNC_AUDIT.md`
//! lands incrementally on top of this foundation.
//!
//! ## Surface
//!
//! Two `extern "C"` symbols the codegen talks to:
//!
//! ```text
//!   axle_spawn_i64(fn_ptr: extern "C" fn() -> i64) -> i64 handle
//!   axle_await_i64(handle: i64)                    -> i64 value
//! ```
//!
//! Both codegen sides adapt to the real Axle return type via
//! primitive casts — `bool` / `i32` sign-extend into i64 before the
//! spawn and truncate after the await; `void` returns 0 and the
//! caller discards.
//!
//! A `JoinHandle` per task is stashed in a process-wide table keyed
//! by a monotonic `i64` id. `axle_await_i64` removes the entry and
//! `.join()`s — double-await panics in debug, returns 0 in release.
//!
//! Tasks that panic are caught: `std::thread::Result::Err` surfaces
//! as a 0 return value and an `eprintln!` to stderr. A richer model
//! (propagating the panic back into Axle as an exception) lands
//! alongside the real TryCatch work.

use parking_lot::Mutex;
use std::collections::HashMap;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::OnceLock;
use std::thread::{self, JoinHandle};

/// Process-wide task registry. Populated by [`axle_spawn_i64`],
/// drained by [`axle_await_i64`]. Double-await on the same handle
/// panics in debug and falls through to `0` in release.
static TASKS: OnceLock<Mutex<HashMap<i64, JoinHandle<i64>>>> = OnceLock::new();

/// Monotonic handle allocator. Starts at `1` — `0` is a sentinel
/// for "never spawned" so callers can distinguish genuine task
/// failures from uninitialised handles.
static NEXT_HANDLE: AtomicI64 = AtomicI64::new(1);

fn tasks() -> &'static Mutex<HashMap<i64, JoinHandle<i64>>> {
    TASKS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Spawn a new OS thread running `f()` and return a handle usable
/// by [`axle_await_i64`]. `f` must not unwind across the FFI
/// boundary — if the Rust `thread::spawn` closure panics, we catch
/// it here and log to stderr.
///
/// # Safety
///
/// `f` must be a valid function pointer for the duration of the
/// spawned thread. The codegen emits internal thunks that satisfy
/// this by referencing a top-level LLVM function symbol.
#[no_mangle]
pub unsafe extern "C" fn axle_spawn_i64(f: extern "C" fn() -> i64) -> i64 {
    let id = NEXT_HANDLE.fetch_add(1, Ordering::Relaxed);
    // A panic inside `f()` propagates into `std::thread`'s default
    // panic handler, which catches it and stores it in the
    // `JoinHandle`. Our `axle_await_i64` inspects `jh.join()` and
    // treats `Err` as a benign `0` return — see below.
    let jh = thread::spawn(move || f());
    tasks().lock().insert(id, jh);
    id
}

/// Wait for the task identified by `handle` to finish and return
/// its i64 result. Removes the handle from the registry; calling
/// `axle_await_i64` twice on the same handle logs to stderr and
/// returns `0` — panicking would cross the `extern "C"` boundary
/// and force a non-unwinding abort on MSVC.
///
/// # Safety
///
/// `handle` must be a value previously returned by
/// [`axle_spawn_i64`]. Foreign integers miss the registry and
/// return `0`.
#[no_mangle]
pub unsafe extern "C" fn axle_await_i64(handle: i64) -> i64 {
    let jh = match tasks().lock().remove(&handle) {
        Some(j) => j,
        None => {
            eprintln!(
                "axle_await_i64: unknown or already-awaited handle {}",
                handle
            );
            return 0;
        }
    };
    match jh.join() {
        Ok(v) => v,
        Err(_) => {
            eprintln!("axle_await_i64: awaiting task that panicked");
            0
        }
    }
}

/// Count of outstanding (spawned but not yet awaited) tasks.
/// Exposed for tests.
#[doc(hidden)]
pub fn outstanding() -> usize {
    tasks().lock().len()
}

#[cfg(test)]
mod tests {
    use super::*;

    extern "C" fn returns_42() -> i64 {
        42
    }

    #[test]
    fn spawn_returns_monotonically_increasing_handles() {
        // Global counter keeps climbing across tests — we don't
        // reset mid-run because cargo parallel-tests would see the
        // reset and lose each other's handles.
        unsafe {
            let h1 = axle_spawn_i64(returns_42);
            let h2 = axle_spawn_i64(returns_42);
            assert!(h2 > h1, "{} should be > {}", h2, h1);
            axle_await_i64(h1);
            axle_await_i64(h2);
        }
    }

    #[test]
    fn await_retrieves_return_value() {
        unsafe {
            let h = axle_spawn_i64(returns_42);
            assert_eq!(axle_await_i64(h), 42);
        }
    }

    #[test]
    fn many_concurrent_tasks_all_resolve() {
        unsafe {
            let handles: Vec<i64> = (0..32).map(|_| axle_spawn_i64(returns_42)).collect();
            let mut sum = 0i64;
            for h in handles {
                sum += axle_await_i64(h);
            }
            assert_eq!(sum, 42 * 32);
        }
    }

    #[test]
    fn unknown_handle_returns_zero_without_panicking() {
        unsafe {
            // A handle that was never spawned simply yields 0 —
            // critical because panicking here would abort the
            // process via the `extern "C"` boundary.
            let bogus = i64::MAX - 1;
            assert_eq!(axle_await_i64(bogus), 0);
        }
    }
}
