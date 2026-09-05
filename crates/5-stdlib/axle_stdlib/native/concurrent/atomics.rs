//! `AtomicI32`, `AtomicI64`, `AtomicBoolean`.
//!
//! Thin wrappers over `std::sync::atomic::Atomic{I32,I64,Bool}`.
//! Mutex isn't needed because each operation is a single hardware
//! atomic.

#![allow(clippy::not_unsafe_ptr_arg_deref)]

use core::sync::atomic::{
    AtomicBool as StdAtomicBool, AtomicI32 as StdAtomicI32, AtomicI64 as StdAtomicI64,
    Ordering as AtomicOrdering,
};

use axle_stdlib_macros::axle_native;

use crate::native::handles;

// ============================================================================
// AtomicI32
// ============================================================================

/// Atomic integer for thread-safe counter.
///
/// Owned exclusively by the handle registry — no `Arc` needed here.
/// `AtomicI32` is `Sync` so `handles::with` (which takes `&T`) can
/// call its methods from any thread without extra wrapping.
pub struct AtomicI32(StdAtomicI32);

impl AtomicI32 {
    pub fn new(initial: i32) -> Self {
        Self(StdAtomicI32::new(initial))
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
fn __axle_stdlib_concurrent_AtomicI32_new(initial: i32) -> i64 {
    handles::register(AtomicI32::new(initial))
}

#[axle_native]
fn __axle_stdlib_concurrent_AtomicI32_get(handle: i64) -> i32 {
    handles::with_or_default::<AtomicI32, i32>(handle, 0, |a| a.get())
}

#[axle_native]
fn __axle_stdlib_concurrent_AtomicI32_set(handle: i64, new_value: i32) {
    let _ = handles::with::<AtomicI32, ()>(handle, |a| a.set(new_value));
}

#[axle_native]
fn __axle_stdlib_concurrent_AtomicI32_incrementAndGet(handle: i64) -> i32 {
    handles::with_or_default::<AtomicI32, i32>(handle, 0, |a| a.increment())
}

#[axle_native]
fn __axle_stdlib_concurrent_AtomicI32_decrementAndGet(handle: i64) -> i32 {
    handles::with_or_default::<AtomicI32, i32>(handle, 0, |a| a.decrement())
}

#[axle_native]
fn __axle_stdlib_concurrent_AtomicI32_addAndGet(handle: i64, delta: i32) -> i32 {
    handles::with_or_default::<AtomicI32, i32>(handle, 0, |a| a.add_and_get(delta))
}

// ============================================================================
// AtomicI64
// ============================================================================

/// 64-bit atomic counter. Owned by the handle registry; `Sync` so
/// `handles::with` can call its methods from any thread without extra wrapping.
pub struct AtomicI64(StdAtomicI64);

impl AtomicI64 {
    pub fn new(v: i64) -> Self {
        Self(StdAtomicI64::new(v))
    }
}

#[axle_native]
fn __axle_stdlib_concurrent_AtomicI64_new(initial: i64) -> i64 {
    handles::register(AtomicI64::new(initial))
}

#[axle_native]
fn __axle_stdlib_concurrent_AtomicI64_get(handle: i64) -> i64 {
    handles::with_or_default::<AtomicI64, i64>(handle, 0, |a| a.0.load(AtomicOrdering::SeqCst))
}

#[axle_native]
fn __axle_stdlib_concurrent_AtomicI64_set(handle: i64, new_value: i64) {
    let _ =
        handles::with::<AtomicI64, ()>(handle, |a| a.0.store(new_value, AtomicOrdering::SeqCst));
}

#[axle_native]
fn __axle_stdlib_concurrent_AtomicI64_incrementAndGet(handle: i64) -> i64 {
    handles::with_or_default::<AtomicI64, i64>(handle, 0, |a| {
        a.0.fetch_add(1, AtomicOrdering::SeqCst) + 1
    })
}

#[axle_native]
fn __axle_stdlib_concurrent_AtomicI64_decrementAndGet(handle: i64) -> i64 {
    handles::with_or_default::<AtomicI64, i64>(handle, 0, |a| {
        a.0.fetch_sub(1, AtomicOrdering::SeqCst) - 1
    })
}

#[axle_native]
fn __axle_stdlib_concurrent_AtomicI64_addAndGet(handle: i64, delta: i64) -> i64 {
    handles::with_or_default::<AtomicI64, i64>(handle, 0, |a| {
        a.0.fetch_add(delta, AtomicOrdering::SeqCst) + delta
    })
}

// ============================================================================
// AtomicBoolean
// ============================================================================

/// Boolean atomic flag. Owned by the handle registry; `Sync` so
/// `handles::with` can call its methods from any thread without extra wrapping.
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
    handles::with_or_default::<AtomicBoolean, bool>(handle, false, |a| {
        a.0.load(AtomicOrdering::SeqCst)
    })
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
    handles::with_or_default::<AtomicBoolean, bool>(handle, false, |a| {
        a.0.compare_exchange(
            expected,
            update,
            AtomicOrdering::SeqCst,
            AtomicOrdering::SeqCst,
        )
        .is_ok()
    })
}

#[axle_native]
fn __axle_stdlib_concurrent_AtomicI32___release(handle: i64) {
    handles::release::<AtomicI32>(handle);
}

#[axle_native]
fn __axle_stdlib_concurrent_AtomicI64___release(handle: i64) {
    handles::release::<AtomicI64>(handle);
}

#[axle_native]
fn __axle_stdlib_concurrent_AtomicBoolean___release(handle: i64) {
    handles::release::<AtomicBoolean>(handle);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_atomic_i32() {
        let counter = AtomicI32::new(0);
        assert_eq!(counter.get(), 0);
        assert_eq!(counter.increment(), 1);
        assert_eq!(counter.add_and_get(5), 6);
    }
}
