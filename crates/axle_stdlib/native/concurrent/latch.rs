//! `CountDownLatch` — one-shot counter that blocks waiters until
//! it reaches zero. Backed by `parking_lot::Mutex` + `Condvar`.

#![allow(clippy::not_unsafe_ptr_arg_deref)]

use axle_runtime::marshal::AxleException;
use axle_stdlib_macros::axle_native;
use parking_lot::Mutex;

use crate::native::handles;

/// Single-shot barrier: `count_down` decrements the counter; `wait_for`
/// blocks until it reaches zero. Backed by a `Mutex<i32>` + `Condvar`.
pub struct CountDownLatch {
    count: Mutex<i32>,
    cvar: parking_lot::Condvar,
}

impl CountDownLatch {
    pub fn new(count: i32) -> Self {
        Self {
            count: Mutex::new(count.max(0)),
            cvar: parking_lot::Condvar::new(),
        }
    }
}

#[axle_native]
fn __axle_stdlib_concurrent_CountDownLatch_new(count: i32) -> i64 {
    handles::register(CountDownLatch::new(count))
}

#[axle_native]
fn __axle_stdlib_concurrent_CountDownLatch_countDown(handle: i64) {
    handles::with_or_raise::<CountDownLatch, (), &str>(
        handle,
        handles::HandleRaise::io("CountDownLatch"),
        (),
        |latch| {
            let mut guard = latch.count.lock();
            if *guard > 0 {
                *guard -= 1;
                if *guard == 0 {
                    latch.cvar.notify_all();
                }
            }
            Ok(())
        },
    );
}

#[axle_native]
fn __axle_stdlib_concurrent_CountDownLatch_waitFor(handle: i64, _err: *mut AxleException) -> bool {
    handles::with_some_or_raise::<CountDownLatch, bool>(
        handle,
        handles::HandleRaise::io("CountDownLatch"),
        || handles::diag::invalid_handle_for("CountDownLatch"),
        false,
        |latch| {
            let mut guard = latch.count.lock();
            while *guard > 0 {
                latch.cvar.wait(&mut guard);
            }
            Some(true)
        },
    )
}

#[axle_native]
fn __axle_stdlib_concurrent_CountDownLatch_waitForWithTimeout(
    handle: i64,
    millis: i64,
    out: *mut bool,
    _err: *mut AxleException,
) -> bool {
    // Two-channel ABI: return value signals "method ran cleanly",
    // `out` carries the actual wait result. On invalid handle we
    // raise + return false; `out` is left untouched.
    let res = handles::with::<CountDownLatch, bool>(handle, |latch| {
        use std::time::Duration;
        let deadline = std::time::Instant::now() + Duration::from_millis(millis.max(0) as u64);
        let mut guard = latch.count.lock();
        while *guard > 0 {
            let now = std::time::Instant::now();
            if now >= deadline {
                return false;
            }
            let remaining = deadline - now;
            // `wait_for` returns a `WaitTimeoutResult` whose
            // `timed_out()` is true on timeout — but we re-check
            // the predicate either way for spurious wake-ups.
            latch.cvar.wait_for(&mut guard, remaining);
        }
        true
    });
    match res {
        Some(v) => {
            // SAFETY: codegen-supplied out-params are non-null +
            // aligned; defensive null-check anyway.
            if !out.is_null() {
                unsafe { *out = v };
            }
            true
        }
        None => {
            AxleException::raise(
                axle_common::lang::exception_name::IO_EXCEPTION,
                &handles::diag::invalid_handle_for("CountDownLatch"),
            );
            false
        }
    }
}

#[axle_native]
fn __axle_stdlib_concurrent_CountDownLatch_getCount(handle: i64) -> i32 {
    handles::with_or_default::<CountDownLatch, i32>(handle, 0, |latch| *latch.count.lock())
}
