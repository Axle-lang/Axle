//! `ReentrantLock`, `ReadWriteLock`, `Semaphore`.
//!
//! Axle has no RAII, so the ABI exposes explicit lock / unlock
//! pairs. The Rust impls back this with the runtime's own primitives.

#![allow(clippy::not_unsafe_ptr_arg_deref)]

use axle_runtime::marshal::AxleException;
use axle_runtime::sync::{Condvar, Mutex};
use axle_runtime::sync::{RawRwLock, ReentrantMutex};
use axle_stdlib_macros::axle_native;

use crate::native::diagnostics;
use crate::native::handles;

// ============================================================================
// ReentrantLock
// ============================================================================
//
// Backed by the runtime's raw re-entrant mutex. The Axle ABI
// exposes explicit `lock()` / `unlock()` pairs (no RAII), and
// `RawReentrantMutex` is exactly that shape: lock / unlock are
// independent operations with no guard to hold across the FFI
// boundary. Reentrant — the owning thread may `lock()` repeatedly
// and must `unlock()` a matching number of times, same contract as
// a reentrant lock.

/// The concrete raw reentrant mutex stored behind a handle.
type RawReentrant = ReentrantMutex;

#[axle_native]
fn __axle_stdlib_concurrent_ReentrantLock_new() -> i64 {
    handles::register::<RawReentrant>(RawReentrant::new())
}

#[axle_native]
fn __axle_stdlib_concurrent_ReentrantLock_lock(handle: i64) {
    handles::with::<RawReentrant, ()>(handle, |m| m.lock());
}

#[axle_native]
fn __axle_stdlib_concurrent_ReentrantLock_tryLock(handle: i64) -> bool {
    handles::with_or_default::<RawReentrant, bool>(handle, false, |m| m.try_lock())
}

#[axle_native]
fn __axle_stdlib_concurrent_ReentrantLock_unlock(handle: i64) {
    handles::with::<RawReentrant, ()>(handle, |m| {
        // The verdict is dropped: the Axle `ReentrantLock` contract pairs
        // every `unlock()` with a prior `lock()` on the same thread, and a
        // caller that breaks it is refused rather than obeyed — the lock
        // answers `false` and stays held by whoever really owns it, so there
        // is nothing here to report and nothing to repair.
        let _ = m.unlock();
    });
}

#[axle_native]
fn __axle_stdlib_concurrent_ReentrantLock_isLocked(handle: i64) -> bool {
    handles::with_or_default::<RawReentrant, bool>(handle, false, |m| m.is_locked())
}

// ============================================================================
// ReadWriteLock
// ============================================================================
//
// `axle_runtime::sync::RawRwLock` Rust-side. The Axle ABI is explicit
// lock/unlock pairs; we use the raw API because Axle has no RAII.

/// Registry handle for a `ReadWriteLock`. Wraps `axle_runtime::sync::RawRwLock`
/// directly — callers take/release via explicit lock/unlock pairs.
pub struct ReadWriteLockHandle(pub RawRwLock);

#[axle_native]
fn __axle_stdlib_concurrent_ReadWriteLock_new() -> i64 {
    handles::register(ReadWriteLockHandle(RawRwLock::new()))
}

#[axle_native]
fn __axle_stdlib_concurrent_ReadWriteLock_readLock(handle: i64) {
    handles::with_or_raise::<ReadWriteLockHandle, (), &str>(
        handle,
        handles::HandleRaise::io("ReadWriteLock"),
        (),
        |l| {
            l.0.lock_shared();
            Ok(())
        },
    );
}

#[axle_native]
fn __axle_stdlib_concurrent_ReadWriteLock_readUnlock(handle: i64) {
    handles::with_or_raise::<ReadWriteLockHandle, (), &str>(
        handle,
        handles::HandleRaise::io("ReadWriteLock"),
        (),
        |l| {
            // SAFETY: every `readUnlock()` is paired with a prior
            // `readLock()` on the same thread — same contract as
            // a read-write lock + the runtime's raw API.
            unsafe { l.0.unlock_shared() };
            Ok(())
        },
    );
}

#[axle_native]
fn __axle_stdlib_concurrent_ReadWriteLock_writeLock(handle: i64) {
    handles::with_or_raise::<ReadWriteLockHandle, (), &str>(
        handle,
        handles::HandleRaise::io("ReadWriteLock"),
        (),
        |l| {
            l.0.lock_exclusive();
            Ok(())
        },
    );
}

#[axle_native]
fn __axle_stdlib_concurrent_ReadWriteLock_writeUnlock(handle: i64) {
    handles::with_or_raise::<ReadWriteLockHandle, (), &str>(
        handle,
        handles::HandleRaise::io("ReadWriteLock"),
        (),
        |l| {
            // SAFETY: paired with a prior `writeLock()` on the same
            // thread (see `readUnlock` for the full contract).
            unsafe { l.0.unlock_exclusive() };
            Ok(())
        },
    );
}

#[axle_native]
fn __axle_stdlib_concurrent_ReadWriteLock_tryReadLock(handle: i64) -> bool {
    handles::with_or_default::<ReadWriteLockHandle, bool>(handle, false, |l| l.0.try_lock_shared())
}

#[axle_native]
fn __axle_stdlib_concurrent_ReadWriteLock_tryWriteLock(handle: i64) -> bool {
    handles::with_or_default::<ReadWriteLockHandle, bool>(handle, false, |l| {
        l.0.try_lock_exclusive()
    })
}

// ============================================================================
// Semaphore
// ============================================================================

/// Counting permit pool. `acquire` blocks until a permit is available;
/// `release` returns one. Backed by a `Mutex<i32>` count + `Condvar`.
pub struct Semaphore {
    permits: Mutex<i32>,
    cvar: Condvar,
}

impl Semaphore {
    pub fn new(permits: i32) -> Self {
        Self {
            permits: Mutex::new(permits.max(0)),
            cvar: Condvar::new(),
        }
    }
}

#[axle_native]
fn __axle_stdlib_concurrent_Semaphore_new(permits: i32) -> i64 {
    handles::register(Semaphore::new(permits))
}

#[axle_native]
fn __axle_stdlib_concurrent_Semaphore_acquire(handle: i64, _err: *mut AxleException) -> bool {
    handles::with_some_or_raise::<Semaphore, bool>(
        handle,
        handles::HandleRaise::io("Semaphore"),
        || diagnostics::invalid_handle_for("Semaphore"),
        false,
        |sem| {
            let mut guard = sem.permits.lock();
            while *guard == 0 {
                sem.cvar.wait(&mut guard);
            }
            *guard -= 1;
            Some(true)
        },
    )
}

#[axle_native]
fn __axle_stdlib_concurrent_Semaphore_tryAcquire(handle: i64) -> bool {
    handles::with_or_default::<Semaphore, bool>(handle, false, |sem| {
        let mut guard = sem.permits.lock();
        if *guard > 0 {
            *guard -= 1;
            true
        } else {
            false
        }
    })
}

#[axle_native]
fn __axle_stdlib_concurrent_Semaphore_release(handle: i64) {
    let _ = handles::with::<Semaphore, ()>(handle, |sem| {
        let mut guard = sem.permits.lock();
        *guard = guard.saturating_add(1);
        sem.cvar.notify_one();
    });
}

#[axle_native]
fn __axle_stdlib_concurrent_Semaphore_availablePermits(handle: i64) -> i32 {
    handles::with_or_default::<Semaphore, i32>(handle, 0, |sem| *sem.permits.lock())
}

#[axle_native]
fn __axle_stdlib_concurrent_ReentrantLock___release(handle: i64) {
    handles::release::<RawReentrant>(handle);
}

#[axle_native]
fn __axle_stdlib_concurrent_ReadWriteLock___release(handle: i64) {
    handles::release::<ReadWriteLockHandle>(handle);
}

#[axle_native]
fn __axle_stdlib_concurrent_Semaphore___release(handle: i64) {
    handles::release::<Semaphore>(handle);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reentrant_lock_is_reentrant() {
        let lock = RawReentrant::new();
        lock.lock();
        // Same thread re-acquires without deadlocking.
        lock.lock();
        assert!(lock.is_locked());
        // No `unsafe` needed, and that is the point of the swap: the lock
        // refuses an unlock from a thread that does not hold it, so a mismatched
        // pair is a `false` answer rather than undefined behaviour.
        assert!(lock.unlock(), "the inner release is this thread's");
        assert!(lock.is_locked(), "an inner unlock does not free the lock");
        assert!(lock.unlock(), "and so is the outer one");
        assert!(!lock.is_locked());
    }
}
