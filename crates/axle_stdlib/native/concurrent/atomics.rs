//! `AtomicInteger`, `AtomicLong`, `AtomicBoolean`.
//!
//! Thin wrappers over `std::sync::atomic::Atomic{I32,I64,Bool}`.
//! Mutex isn't needed because each operation is a single hardware
//! atomic.

#![allow(clippy::not_unsafe_ptr_arg_deref)]

use std::sync::atomic::{
    AtomicBool as StdAtomicBool, AtomicI32, AtomicI64, Ordering as AtomicOrdering,
};

use axle_stdlib_macros::axle_native;

use crate::native::handles;

// ============================================================================
// AtomicInteger
// ============================================================================

/// Atomic integer for thread-safe counter.
///
/// Owned exclusively by the handle registry — no `Arc` needed here.
/// `AtomicI32` is `Sync` so `handles::with` (which takes `&T`) can
/// call its methods from any thread without extra wrapping.
pub struct AtomicInteger(AtomicI32);

impl AtomicInteger {
    pub fn new(initial: i32) -> Self {
        Self(AtomicI32::new(initial))
    }

    pub fn get(&self) -> i32 {
        self.0.load(AtomicOrdering::SeqCst)
    }

    pub fn set(&self, new_value: i32) {
        self.0.store(new_value, AtomicOrdering::SeqCst);
    }

    pub fn increment(&self) -> i32 {
        self.0.fetch_add(1, AtomicOrdering::SeqCst) + 1
    }

    pub fn decrement(&self) -> i32 {
        self.0.fetch_sub(1, AtomicOrdering::SeqCst) - 1
    }

    pub fn add_and_get(&self, delta: i32) -> i32 {
        self.0.fetch_add(delta, AtomicOrdering::SeqCst) + delta
    }
}

#[axle_native]
fn __axle_stdlib_concurrent_AtomicInteger_new(initial: i32) -> i64 {
    handles::register(AtomicInteger::new(initial))
}

#[axle_native]
fn __axle_stdlib_concurrent_AtomicInteger_get(handle: i64) -> i32 {
    handles::with_or_default::<AtomicInteger, i32>(handle, 0, |a| a.get())
}

#[axle_native]
fn __axle_stdlib_concurrent_AtomicInteger_set(handle: i64, new_value: i32) {
    let _ = handles::with::<AtomicInteger, ()>(handle, |a| a.set(new_value));
}

#[axle_native]
fn __axle_stdlib_concurrent_AtomicInteger_increment(handle: i64) -> i32 {
    handles::with_or_default::<AtomicInteger, i32>(handle, 0, |a| a.increment())
}

#[axle_native]
fn __axle_stdlib_concurrent_AtomicInteger_decrement(handle: i64) -> i32 {
    handles::with_or_default::<AtomicInteger, i32>(handle, 0, |a| a.decrement())
}

#[axle_native]
fn __axle_stdlib_concurrent_AtomicInteger_addAndGet(handle: i64, delta: i32) -> i32 {
    handles::with_or_default::<AtomicInteger, i32>(handle, 0, |a| a.add_and_get(delta))
}

// ============================================================================
// AtomicLong
// ============================================================================

pub struct AtomicLong(AtomicI64);

impl AtomicLong {
    pub fn new(v: i64) -> Self {
        Self(AtomicI64::new(v))
    }
}

#[axle_native]
fn __axle_stdlib_concurrent_AtomicLong_new(initial: i64) -> i64 {
    handles::register(AtomicLong::new(initial))
}

#[axle_native]
fn __axle_stdlib_concurrent_AtomicLong_get(handle: i64) -> i64 {
    handles::with_or_default::<AtomicLong, i64>(handle, 0, |a| a.0.load(AtomicOrdering::SeqCst))
}

#[axle_native]
fn __axle_stdlib_concurrent_AtomicLong_set(handle: i64, new_value: i64) {
    let _ =
        handles::with::<AtomicLong, ()>(handle, |a| a.0.store(new_value, AtomicOrdering::SeqCst));
}

#[axle_native]
fn __axle_stdlib_concurrent_AtomicLong_incrementAndGet(handle: i64) -> i64 {
    handles::with::<AtomicLong, i64>(handle, |a| a.0.fetch_add(1, AtomicOrdering::SeqCst) + 1)
        .unwrap_or(0)
}

#[axle_native]
fn __axle_stdlib_concurrent_AtomicLong_decrementAndGet(handle: i64) -> i64 {
    handles::with::<AtomicLong, i64>(handle, |a| a.0.fetch_sub(1, AtomicOrdering::SeqCst) - 1)
        .unwrap_or(0)
}

#[axle_native]
fn __axle_stdlib_concurrent_AtomicLong_addAndGet(handle: i64, delta: i64) -> i64 {
    handles::with::<AtomicLong, i64>(handle, |a| {
        a.0.fetch_add(delta, AtomicOrdering::SeqCst) + delta
    })
    .unwrap_or(0)
}

// ============================================================================
// AtomicBoolean
// ============================================================================

pub struct AtomicBoolean(StdAtomicBool);

impl AtomicBoolean {
    pub fn new(v: bool) -> Self {
        Self(StdAtomicBool::new(v))
    }
}

#[axle_native]
fn __axle_stdlib_concurrent_AtomicBoolean_new(initial: bool) -> i64 {
    handles::register(AtomicBoolean::new(initial))
}

#[axle_native]
fn __axle_stdlib_concurrent_AtomicBoolean_get(handle: i64) -> bool {
    handles::with::<AtomicBoolean, bool>(handle, |a| a.0.load(AtomicOrdering::SeqCst))
        .unwrap_or(false)
}

#[axle_native]
fn __axle_stdlib_concurrent_AtomicBoolean_set(handle: i64, new_value: bool) {
    let _ = handles::with::<AtomicBoolean, ()>(handle, |a| {
        a.0.store(new_value, AtomicOrdering::SeqCst)
    });
}

#[axle_native]
fn __axle_stdlib_concurrent_AtomicBoolean_compareAndSet(
    handle: i64,
    expected: bool,
    update: bool,
) -> bool {
    handles::with::<AtomicBoolean, bool>(handle, |a| {
        a.0.compare_exchange(
            expected,
            update,
            AtomicOrdering::SeqCst,
            AtomicOrdering::SeqCst,
        )
        .is_ok()
    })
    .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_atomic_integer() {
        let counter = AtomicInteger::new(0);
        assert_eq!(counter.get(), 0);
        assert_eq!(counter.increment(), 1);
        assert_eq!(counter.add_and_get(5), 6);
    }
}
