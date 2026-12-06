//! `AtomicI32`, `AtomicI64`, `AtomicBoolean`.
//!
//! Thin wrappers over `core::sync::atomic::Atomic{I32,I64,Bool}`, each a single
//! hardware atomic per operation. The handle registry owns the value outright,
//! so no `Arc` and no `Mutex` enter the picture — and the `Sync` every one of
//! them carries is what lets `handles::with`, which takes `&T`, call their
//! methods from any thread.
//!
//! Every accessor is `SeqCst` unless its name states a weaker order
//! (`getAcquire`, `setRelease`, `compareAndSetAcqRel`): the ordering is the
//! program's choice, spelled at the call site, never a relaxation the runtime
//! applies on its own.
//!
//! The counters wrap, as Axle integer arithmetic does: the hardware add
//! already wraps, and the new value handed back is derived from the old one
//! with the same wrapping add, never a checked one that would panic across the
//! `extern "C"` boundary in a build with overflow checks on.

#![allow(clippy::not_unsafe_ptr_arg_deref)]

use core::mem::{align_of, size_of};
use core::sync::atomic::{
    AtomicBool as StdAtomicBool, AtomicI32 as StdAtomicI32, AtomicI64 as StdAtomicI64,
    Ordering as AtomicOrdering,
};

use axle_stdlib_macros::axle_native;

use crate::native::handles;

// The layout codegen's inline atomics assume: the cell behind a handle is
// exactly its integer, at its natural alignment.
const _: () = {
    assert!(size_of::<AtomicI32>() == 4 && align_of::<AtomicI32>() == 4);
    assert!(size_of::<AtomicI64>() == 8 && align_of::<AtomicI64>() == 8);
    assert!(size_of::<AtomicBoolean>() == 1 && align_of::<AtomicBoolean>() == 1);
};

// ============================================================================
// AtomicI32
// ============================================================================

/// 32-bit atomic counter.
///
/// `repr(transparent)`: the handle is the address of this cell, and codegen
/// operates on that address as a bare `i32` (`AtomicLowering`), so the layout
/// is a contract and not an accident.
#[repr(transparent)]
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
        self.0.fetch_add(1, AtomicOrdering::SeqCst).wrapping_add(1)
    }

    pub fn decrement(&self) -> i32 {
        self.0.fetch_sub(1, AtomicOrdering::SeqCst).wrapping_sub(1)
    }

    pub fn add_and_get(&self, delta: i32) -> i32 {
        self.0
            .fetch_add(delta, AtomicOrdering::SeqCst)
            .wrapping_add(delta)
    }

    pub fn compare_and_set(&self, expected: i32, update: i32) -> bool {
        self.0
            .compare_exchange(
                expected,
                update,
                AtomicOrdering::SeqCst,
                AtomicOrdering::SeqCst,
            )
            .is_ok()
    }

    pub fn swap(&self, new_value: i32) -> i32 {
        self.0.swap(new_value, AtomicOrdering::SeqCst)
    }

    pub fn get_acquire(&self) -> i32 {
        self.0.load(AtomicOrdering::Acquire)
    }

    pub fn set_release(&self, new_value: i32) {
        self.0.store(new_value, AtomicOrdering::Release);
    }

    pub fn compare_and_set_acq_rel(&self, expected: i32, update: i32) -> bool {
        self.0
            .compare_exchange(
                expected,
                update,
                AtomicOrdering::AcqRel,
                AtomicOrdering::Acquire,
            )
            .is_ok()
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
    handles::with_or_default::<AtomicI32, ()>(handle, (), |a| a.set(new_value));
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

#[axle_native]
fn __axle_stdlib_concurrent_AtomicI32_compareAndSet(
    handle: i64,
    expected: i32,
    update: i32,
) -> bool {
    handles::with_or_default::<AtomicI32, bool>(handle, false, |a| {
        a.compare_and_set(expected, update)
    })
}

#[axle_native]
fn __axle_stdlib_concurrent_AtomicI32_swap(handle: i64, new_value: i32) -> i32 {
    handles::with_or_default::<AtomicI32, i32>(handle, 0, |a| a.swap(new_value))
}

#[axle_native]
fn __axle_stdlib_concurrent_AtomicI32_getAcquire(handle: i64) -> i32 {
    handles::with_or_default::<AtomicI32, i32>(handle, 0, |a| a.get_acquire())
}

#[axle_native]
fn __axle_stdlib_concurrent_AtomicI32_setRelease(handle: i64, new_value: i32) {
    handles::with_or_default::<AtomicI32, ()>(handle, (), |a| a.set_release(new_value));
}

#[axle_native]
fn __axle_stdlib_concurrent_AtomicI32_compareAndSetAcqRel(
    handle: i64,
    expected: i32,
    update: i32,
) -> bool {
    handles::with_or_default::<AtomicI32, bool>(handle, false, |a| {
        a.compare_and_set_acq_rel(expected, update)
    })
}

// ============================================================================
// AtomicI64
// ============================================================================

/// 64-bit atomic counter. Laid out as a bare `i64`, as [`AtomicI32`] is an `i32`.
#[repr(transparent)]
pub struct AtomicI64(StdAtomicI64);

impl AtomicI64 {
    pub fn new(initial: i64) -> Self {
        Self(StdAtomicI64::new(initial))
    }

    pub fn get(&self) -> i64 {
        self.0.load(AtomicOrdering::SeqCst)
    }

    pub fn set(&self, new_value: i64) {
        self.0.store(new_value, AtomicOrdering::SeqCst);
    }

    pub fn increment(&self) -> i64 {
        self.0.fetch_add(1, AtomicOrdering::SeqCst).wrapping_add(1)
    }

    pub fn decrement(&self) -> i64 {
        self.0.fetch_sub(1, AtomicOrdering::SeqCst).wrapping_sub(1)
    }

    pub fn add_and_get(&self, delta: i64) -> i64 {
        self.0
            .fetch_add(delta, AtomicOrdering::SeqCst)
            .wrapping_add(delta)
    }

    pub fn compare_and_set(&self, expected: i64, update: i64) -> bool {
        self.0
            .compare_exchange(
                expected,
                update,
                AtomicOrdering::SeqCst,
                AtomicOrdering::SeqCst,
            )
            .is_ok()
    }

    pub fn swap(&self, new_value: i64) -> i64 {
        self.0.swap(new_value, AtomicOrdering::SeqCst)
    }

    pub fn get_acquire(&self) -> i64 {
        self.0.load(AtomicOrdering::Acquire)
    }

    pub fn set_release(&self, new_value: i64) {
        self.0.store(new_value, AtomicOrdering::Release);
    }

    pub fn compare_and_set_acq_rel(&self, expected: i64, update: i64) -> bool {
        self.0
            .compare_exchange(
                expected,
                update,
                AtomicOrdering::AcqRel,
                AtomicOrdering::Acquire,
            )
            .is_ok()
    }
}

#[axle_native]
fn __axle_stdlib_concurrent_AtomicI64_new(initial: i64) -> i64 {
    handles::register(AtomicI64::new(initial))
}

#[axle_native]
fn __axle_stdlib_concurrent_AtomicI64_get(handle: i64) -> i64 {
    handles::with_or_default::<AtomicI64, i64>(handle, 0, |a| a.get())
}

#[axle_native]
fn __axle_stdlib_concurrent_AtomicI64_set(handle: i64, new_value: i64) {
    handles::with_or_default::<AtomicI64, ()>(handle, (), |a| a.set(new_value));
}

#[axle_native]
fn __axle_stdlib_concurrent_AtomicI64_incrementAndGet(handle: i64) -> i64 {
    handles::with_or_default::<AtomicI64, i64>(handle, 0, |a| a.increment())
}

#[axle_native]
fn __axle_stdlib_concurrent_AtomicI64_decrementAndGet(handle: i64) -> i64 {
    handles::with_or_default::<AtomicI64, i64>(handle, 0, |a| a.decrement())
}

#[axle_native]
fn __axle_stdlib_concurrent_AtomicI64_addAndGet(handle: i64, delta: i64) -> i64 {
    handles::with_or_default::<AtomicI64, i64>(handle, 0, |a| a.add_and_get(delta))
}

#[axle_native]
fn __axle_stdlib_concurrent_AtomicI64_compareAndSet(
    handle: i64,
    expected: i64,
    update: i64,
) -> bool {
    handles::with_or_default::<AtomicI64, bool>(handle, false, |a| {
        a.compare_and_set(expected, update)
    })
}

#[axle_native]
fn __axle_stdlib_concurrent_AtomicI64_swap(handle: i64, new_value: i64) -> i64 {
    handles::with_or_default::<AtomicI64, i64>(handle, 0, |a| a.swap(new_value))
}

#[axle_native]
fn __axle_stdlib_concurrent_AtomicI64_getAcquire(handle: i64) -> i64 {
    handles::with_or_default::<AtomicI64, i64>(handle, 0, |a| a.get_acquire())
}

#[axle_native]
fn __axle_stdlib_concurrent_AtomicI64_setRelease(handle: i64, new_value: i64) {
    handles::with_or_default::<AtomicI64, ()>(handle, (), |a| a.set_release(new_value));
}

#[axle_native]
fn __axle_stdlib_concurrent_AtomicI64_compareAndSetAcqRel(
    handle: i64,
    expected: i64,
    update: i64,
) -> bool {
    handles::with_or_default::<AtomicI64, bool>(handle, false, |a| {
        a.compare_and_set_acq_rel(expected, update)
    })
}

// ============================================================================
// AtomicBoolean
// ============================================================================

/// Boolean atomic flag. Laid out as one byte, which codegen reads and writes as
/// an `i8`.
#[repr(transparent)]
pub struct AtomicBoolean(StdAtomicBool);

impl AtomicBoolean {
    pub fn new(initial: bool) -> Self {
        Self(StdAtomicBool::new(initial))
    }

    pub fn get(&self) -> bool {
        self.0.load(AtomicOrdering::SeqCst)
    }

    pub fn set(&self, new_value: bool) {
        self.0.store(new_value, AtomicOrdering::SeqCst);
    }

    pub fn compare_and_set(&self, expected: bool, update: bool) -> bool {
        self.0
            .compare_exchange(
                expected,
                update,
                AtomicOrdering::SeqCst,
                AtomicOrdering::SeqCst,
            )
            .is_ok()
    }

    pub fn get_acquire(&self) -> bool {
        self.0.load(AtomicOrdering::Acquire)
    }

    pub fn set_release(&self, new_value: bool) {
        self.0.store(new_value, AtomicOrdering::Release);
    }

    pub fn compare_and_set_acq_rel(&self, expected: bool, update: bool) -> bool {
        self.0
            .compare_exchange(
                expected,
                update,
                AtomicOrdering::AcqRel,
                AtomicOrdering::Acquire,
            )
            .is_ok()
    }
}

#[axle_native]
fn __axle_stdlib_concurrent_AtomicBoolean_new(initial: bool) -> i64 {
    handles::register(AtomicBoolean::new(initial))
}

#[axle_native]
fn __axle_stdlib_concurrent_AtomicBoolean_get(handle: i64) -> bool {
    handles::with_or_default::<AtomicBoolean, bool>(handle, false, |a| a.get())
}

#[axle_native]
fn __axle_stdlib_concurrent_AtomicBoolean_set(handle: i64, new_value: bool) {
    handles::with_or_default::<AtomicBoolean, ()>(handle, (), |a| a.set(new_value));
}

#[axle_native]
fn __axle_stdlib_concurrent_AtomicBoolean_compareAndSet(
    handle: i64,
    expected: bool,
    update: bool,
) -> bool {
    handles::with_or_default::<AtomicBoolean, bool>(handle, false, |a| {
        a.compare_and_set(expected, update)
    })
}

#[axle_native]
fn __axle_stdlib_concurrent_AtomicBoolean_getAcquire(handle: i64) -> bool {
    handles::with_or_default::<AtomicBoolean, bool>(handle, false, |a| a.get_acquire())
}

#[axle_native]
fn __axle_stdlib_concurrent_AtomicBoolean_setRelease(handle: i64, new_value: bool) {
    handles::with_or_default::<AtomicBoolean, ()>(handle, (), |a| a.set_release(new_value));
}

#[axle_native]
fn __axle_stdlib_concurrent_AtomicBoolean_compareAndSetAcqRel(
    handle: i64,
    expected: bool,
    update: bool,
) -> bool {
    handles::with_or_default::<AtomicBoolean, bool>(handle, false, |a| {
        a.compare_and_set_acq_rel(expected, update)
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
    fn test_atomic_i32_get_increment_and_add_return_each_new_value() {
        let counter = AtomicI32::new(0);
        assert_eq!(counter.get(), 0);
        assert_eq!(counter.increment(), 1);
        assert_eq!(counter.add_and_get(5), 6);
    }

    #[test]
    fn test_atomic_i32_compare_and_set_stores_when_the_witness_matches() {
        let counter = AtomicI32::new(7);
        assert!(counter.compare_and_set(7, 9));
        assert_eq!(counter.get(), 9);
    }

    #[test]
    fn test_atomic_i32_compare_and_set_stores_nothing_when_the_witness_differs() {
        let counter = AtomicI32::new(7);
        assert!(!counter.compare_and_set(8, 9));
        assert_eq!(counter.get(), 7);
    }

    #[test]
    fn test_atomic_i32_increment_at_the_maximum_wraps_like_axle_arithmetic() {
        let a = AtomicI32::new(i32::MAX);
        assert_eq!(a.increment(), i32::MIN);
        assert_eq!(a.get(), i32::MIN);
        assert_eq!(a.decrement(), i32::MAX);
        assert_eq!(a.add_and_get(2), i32::MIN + 1);
    }

    #[test]
    fn test_atomic_i32_swap_returns_the_value_it_replaced() {
        let counter = AtomicI32::new(7);
        assert_eq!(counter.swap(11), 7);
        assert_eq!(counter.get(), 11);
    }

    #[test]
    fn test_atomic_i64_get_increment_and_add_return_each_new_value() {
        let counter = AtomicI64::new(0);
        assert_eq!(counter.get(), 0);
        assert_eq!(counter.increment(), 1);
        assert_eq!(counter.add_and_get(5), 6);
        assert_eq!(counter.decrement(), 5);
    }

    // The methods above pin the semantics; this one pins the ABI. A binding
    // that names the wrong method, or the wrong width, still compiles, and
    // only driving the exported symbol — the path Axle source actually
    // calls — answers whether the handle reaches the operation it promises.
    #[test]
    fn test_atomic_i64_compare_and_set_and_swap_observe_each_transition() {
        let handle = __axle_stdlib_concurrent_AtomicI64_new(100);
        assert!(__axle_stdlib_concurrent_AtomicI64_compareAndSet(
            handle, 100, 250
        ));
        assert_eq!(__axle_stdlib_concurrent_AtomicI64_get(handle), 250);
        assert!(!__axle_stdlib_concurrent_AtomicI64_compareAndSet(
            handle, 100, 300
        ));
        assert_eq!(__axle_stdlib_concurrent_AtomicI64_get(handle), 250);
        assert_eq!(__axle_stdlib_concurrent_AtomicI64_swap(handle, 7), 250);
        assert_eq!(__axle_stdlib_concurrent_AtomicI64_get(handle), 7);
        __axle_stdlib_concurrent_AtomicI64___release(handle);
    }

    #[test]
    fn test_atomic_ordering_variants_round_trip_and_report_the_swap() {
        let handle = __axle_stdlib_concurrent_AtomicI32_new(1);
        __axle_stdlib_concurrent_AtomicI32_setRelease(handle, 5);
        assert_eq!(__axle_stdlib_concurrent_AtomicI32_getAcquire(handle), 5);
        assert!(__axle_stdlib_concurrent_AtomicI32_compareAndSetAcqRel(
            handle, 5, 6
        ));
        assert!(!__axle_stdlib_concurrent_AtomicI32_compareAndSetAcqRel(
            handle, 5, 7
        ));
        assert_eq!(__axle_stdlib_concurrent_AtomicI32_getAcquire(handle), 6);
        __axle_stdlib_concurrent_AtomicI32___release(handle);

        let flag = __axle_stdlib_concurrent_AtomicBoolean_new(false);
        __axle_stdlib_concurrent_AtomicBoolean_setRelease(flag, true);
        assert!(__axle_stdlib_concurrent_AtomicBoolean_getAcquire(flag));
        __axle_stdlib_concurrent_AtomicBoolean___release(flag);
        assert!(!__axle_stdlib_concurrent_AtomicBoolean_getAcquire(0));
    }

    #[test]
    fn test_atomic_boolean_set_then_get_observes_the_store() {
        let flag = AtomicBoolean::new(false);
        assert!(!flag.get());
        flag.set(true);
        assert!(flag.get());
    }

    // The ABI half of the flag, for the reason the `AtomicI64` case gives.
    #[test]
    fn test_atomic_boolean_compare_and_set_reports_whether_it_swapped() {
        let handle = __axle_stdlib_concurrent_AtomicBoolean_new(false);
        assert!(__axle_stdlib_concurrent_AtomicBoolean_compareAndSet(
            handle, false, true
        ));
        assert!(__axle_stdlib_concurrent_AtomicBoolean_get(handle));
        assert!(!__axle_stdlib_concurrent_AtomicBoolean_compareAndSet(
            handle, false, true
        ));
        assert!(__axle_stdlib_concurrent_AtomicBoolean_get(handle));
        __axle_stdlib_concurrent_AtomicBoolean___release(handle);
    }

    // A default-constructed instance carries handle 0, so every accessor's
    // null path is reachable; it must answer the documented default rather
    // than dereference the sentinel.
    #[test]
    fn test_every_atomic_null_handle_answers_its_default() {
        assert_eq!(__axle_stdlib_concurrent_AtomicI32_get(0), 0);
        assert!(!__axle_stdlib_concurrent_AtomicI32_compareAndSet(0, 0, 1));
        assert_eq!(__axle_stdlib_concurrent_AtomicI32_swap(0, 1), 0);

        assert_eq!(__axle_stdlib_concurrent_AtomicI64_get(0), 0);
        assert!(!__axle_stdlib_concurrent_AtomicI64_compareAndSet(0, 0, 1));
        assert_eq!(__axle_stdlib_concurrent_AtomicI64_swap(0, 1), 0);

        assert!(!__axle_stdlib_concurrent_AtomicBoolean_get(0));
        assert!(!__axle_stdlib_concurrent_AtomicBoolean_compareAndSet(
            0, false, true
        ));
    }
}
