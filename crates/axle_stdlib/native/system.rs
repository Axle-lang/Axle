//! `std/system` — process lifecycle FFI exports.
//!
//! Audit AXLE_STDLIB_REFONTE.md §4.2, §7, §8. The three prelude
//! functions `exit`, `sleep`, `now` migrate out of the hardcoded
//! `axle_runtime::ffi` registry into a proper stdlib module here.
//! They are the simplest possible `#[axle_native]` targets: no
//! `throws`, primitive types only, no handle table.
//!
//! The FFI names follow §7 mangling:
//! `std/system::exit` → `__axle_stdlib_system_exit`, etc.
//!
//! Until audit Phase 8 swaps the hardcoded registry out, the
//! runtime still exposes `__axle_exit` / `__axle_sleep` /
//! `__axle_now` symbols; the fresh `__axle_stdlib_system_*`
//! symbols published here are the *new* path, available in
//! parallel.

use axle_stdlib_macros::axle_native;

/// Terminate the process with the given exit code.
///
/// Maps to `std/system::exit(code : i32) : void`.
#[axle_native]
fn __axle_stdlib_system_exit(code: i32) {
    std::process::exit(code);
}

/// Block the current thread for `ms` milliseconds.
///
/// Maps to `std/system::sleep(ms : i64) : void`.
#[axle_native]
fn __axle_stdlib_system_sleep(ms: i64) {
    if ms > 0 {
        std::thread::sleep(std::time::Duration::from_millis(ms as u64));
    }
}

/// Current wall-clock time as a 64-bit millisecond timestamp.
///
/// Maps to `std/system::now() : i64`.
#[axle_native]
fn __axle_stdlib_system_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sleep_zero_returns_immediately() {
        // Non-positive durations must be a no-op so negative user
        // arguments don't panic inside `Duration::from_millis`.
        __axle_stdlib_system_sleep(0);
        __axle_stdlib_system_sleep(-5);
    }

    #[test]
    fn now_is_monotonic_across_two_calls() {
        let a = __axle_stdlib_system_now();
        let b = __axle_stdlib_system_now();
        assert!(b >= a);
    }
}
