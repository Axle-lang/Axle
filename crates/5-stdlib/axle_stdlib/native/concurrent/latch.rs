//! `CountDownLatch` — one-shot counter that blocks waiters until
//! it reaches zero. Backed by the runtime's own `Mutex` + `Condvar`.

#![allow(clippy::not_unsafe_ptr_arg_deref)]

use core::time::Duration;

use axle_common::lang::exception_name;

use axle_runtime::marshal::AxleException;
use axle_runtime::os_time::monotonic_nanos;
use axle_runtime::sync::{Condvar, Mutex};
use axle_stdlib_macros::axle_native;

use crate::native::{diagnostics, handles};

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
        // The monotonic clock, not the wall clock: a deadline compared
        // against a clock the machine can re-synchronise would move under the
        // waiter, in either direction.
        let deadline = monotonic_nanos().saturating_add(millis.max(0).saturating_mul(1_000_000));
        let mut guard = latch.count.lock();
        while *guard > 0 {
            let remaining = deadline - monotonic_nanos();
            if remaining <= 0 {
                return false;
            }
            let remaining = Duration::from_nanos(remaining as u64);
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
                exception_name::IO_EXCEPTION,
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

#[axle_native]
fn __axle_stdlib_concurrent_CountDownLatch___release(handle: i64) {
    handles::release::<CountDownLatch>(handle);
}
