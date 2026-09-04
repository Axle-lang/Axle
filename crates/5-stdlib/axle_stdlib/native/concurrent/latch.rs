//! `CountDownLatch` — one-shot counter that blocks waiters until
//! it reaches zero. Backed by the runtime's own `Mutex` + `Condvar`.

#![allow(clippy::not_unsafe_ptr_arg_deref)]

use axle_runtime::marshal::AxleException;
use axle_runtime::sync::{Condvar, Mutex};
use axle_stdlib_macros::axle_native;

use crate::native::diagnostics;
use crate::native::handles;

/// Single-shot barrier: `count_down` decrements the counter; `wait_for`
/// blocks until it reaches zero. Backed by a `Mutex<i32>` + `Condvar`.
pub struct CountDownLatch {
    count: Mutex<i32>,
    cvar: Condvar,
}

impl CountDownLatch {
    pub fn new(count: i32) -> Self {
        Self {
            count: Mutex::new(count.max(0)),
            cvar: Condvar::new(),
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
        || diagnostics::invalid_handle_for("CountDownLatch"),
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
    _err: *mut AxleException,
) -> bool {
    // Returns the wait result directly: `true` once the latch reached
    // zero, `false` on timeout. An invalid handle raises (the `_err`
    // placeholder is codegen-omitted) and the `false` is never observed.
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
            // The wait reports nothing, and nothing is asked of it: a
            // timeout and a spurious wake-up are the same event to this loop,
            // which re-tests the predicate and the deadline either way.
            latch.cvar.wait_for(&mut guard, remaining);
        }
        true
    });
    match res {
        Some(v) => v,
        None => {
            AxleException::raise(
                axle_common::lang::exception_name::IO_EXCEPTION,
                &diagnostics::invalid_handle_for("CountDownLatch"),
            );
            false
        }
    }
}

#[axle_native]
fn __axle_stdlib_concurrent_CountDownLatch_getCount(handle: i64) -> i32 {
    handles::with_or_default::<CountDownLatch, i32>(handle, 0, |latch| *latch.count.lock())
}
