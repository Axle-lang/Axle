//! Runtime mutex primitives for `synchronized (lock) { ... }` lowering.
//!
//! Audit V4 §18 Phase H.4. Exposes two `#[no_mangle]` symbols the
//! codegen brackets a `synchronized` body with:
//!
//!   axle_mutex_lock(lock_ptr)
//!   axle_mutex_unlock(lock_ptr)
//!
//! ## MVP scope
//!
//! The runtime currently implements an **advisory / debug-only** lock
//! that tracks acquire/release balance but does not actually block
//! threads. Rationale: `MutexGuard` isn't `Send`, so a
//! `HashMap<usize, MutexGuard>` stored in a global `OnceLock<Mutex<_>>`
//! won't type-check without unsafe lifetime hackery. A full blocking
//! implementation lands alongside the async runtime in a later phase
//! (audit references `axle_mutex_lock/unlock` — semantics TBD).
//!
//! For now the codegen's call sequence (lock → body → unlock) is
//! sufficient to prove the pipeline; programs that truly depend on
//! cross-thread mutual exclusion don't exist yet (spawn/await are
//! still `Unsupported`).

use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;

/// Debug counter: total `axle_mutex_lock` calls. Exposed so tests
/// can verify the codegen emits one lock per `synchronized` entry.
static LOCKS: AtomicU64 = AtomicU64::new(0);
/// Debug counter: total `axle_mutex_unlock` calls. Must equal
/// `LOCKS` at program exit in a well-formed Axle program.
static UNLOCKS: AtomicU64 = AtomicU64::new(0);

/// Acquire-count registry. Each `lock_ptr` key maps to the number
/// of currently-outstanding acquires. Zero or missing entries mean
/// the lock is free. This is the advisory bookkeeping — it doesn't
/// actually block threads.
static ACQUIRE_COUNTS: OnceLock<parking_lot::Mutex<HashMap<usize, u32>>> = OnceLock::new();

fn counts() -> &'static parking_lot::Mutex<HashMap<usize, u32>> {
    ACQUIRE_COUNTS.get_or_init(|| parking_lot::Mutex::new(HashMap::new()))
}

/// Advisory lock: increments the acquire counter for `lock_ptr`.
/// Does not block — any competing thread proceeds.
///
/// # Safety
/// `lock_ptr` is used as an opaque key. It need not dereference.
#[no_mangle]
pub unsafe extern "C" fn axle_mutex_lock(lock_ptr: *const c_void) {
    let key = lock_ptr as usize;
    LOCKS.fetch_add(1, Ordering::Relaxed);
    let mut c = counts().lock();
    *c.entry(key).or_insert(0) += 1;
}

/// Release the advisory lock. Decrements the acquire counter; a
/// stray release (no matching acquire) is a no-op in release builds
/// and a `debug_assert!` failure in debug builds.
///
/// # Safety
/// `lock_ptr` must match a prior `axle_mutex_lock(lock_ptr)` call.
#[no_mangle]
pub unsafe extern "C" fn axle_mutex_unlock(lock_ptr: *const c_void) {
    let key = lock_ptr as usize;
    UNLOCKS.fetch_add(1, Ordering::Relaxed);
    let mut c = counts().lock();
    match c.get_mut(&key) {
        Some(n) if *n > 0 => {
            *n -= 1;
            if *n == 0 {
                c.remove(&key);
            }
        }
        _ => {
            debug_assert!(false, "axle_mutex_unlock: no matching lock for ptr {key:#x}");
        }
    }
}

/// Reset the debug counters. Exposed for tests only.
#[doc(hidden)]
pub fn __reset_counters_for_tests() {
    LOCKS.store(0, Ordering::Relaxed);
    UNLOCKS.store(0, Ordering::Relaxed);
    counts().lock().clear();
}

/// Expose the current lock count for tests / debugging.
#[doc(hidden)]
pub fn locks_count() -> u64 {
    LOCKS.load(Ordering::Relaxed)
}

/// Expose the current unlock count for tests / debugging.
#[doc(hidden)]
pub fn unlocks_count() -> u64 {
    UNLOCKS.load(Ordering::Relaxed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with_fresh_state(f: impl FnOnce()) {
        __reset_counters_for_tests();
        f();
    }

    #[test]
    fn lock_unlock_increment_counters() {
        with_fresh_state(|| {
            let ptr = 0x1000 as *const c_void;
            unsafe {
                axle_mutex_lock(ptr);
                assert_eq!(locks_count(), 1);
                axle_mutex_unlock(ptr);
                assert_eq!(unlocks_count(), 1);
            }
        });
    }

    #[test]
    fn nested_locks_balance() {
        with_fresh_state(|| {
            let ptr = 0x2000 as *const c_void;
            unsafe {
                axle_mutex_lock(ptr);
                axle_mutex_lock(ptr);
                axle_mutex_unlock(ptr);
                axle_mutex_unlock(ptr);
                assert_eq!(locks_count(), 2);
                assert_eq!(unlocks_count(), 2);
            }
        });
    }

    #[test]
    fn distinct_pointers_are_independent() {
        with_fresh_state(|| {
            let a = 0x3000 as *const c_void;
            let b = 0x3008 as *const c_void;
            unsafe {
                axle_mutex_lock(a);
                axle_mutex_lock(b);
                axle_mutex_unlock(b);
                axle_mutex_unlock(a);
            }
        });
    }
}
