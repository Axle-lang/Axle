//! Runtime mutex primitives for `synchronized (lock) { ... }` lowering.
//!
//! Audit V4 §18 Phase H.4 + the follow-up listed under
//! `remaining.md#Mutex blocking`.
//!
//! ## Semantics
//!
//! Per-key **re-entrant** blocking mutex, matching Java's
//! `synchronized` semantics: a thread that already owns a lock can
//! re-enter it without blocking; a different thread that attempts to
//! acquire the same key blocks until the owner's reentrance counter
//! drops to zero.
//!
//! Two `#[no_mangle]` symbols back the codegen:
//!
//! ```text
//!   axle_mutex_lock(lock_ptr)     // may block
//!   axle_mutex_unlock(lock_ptr)
//! ```
//!
//! The `lock_ptr` is treated purely as an opaque key — the runtime
//! never dereferences it. A `HashMap<usize, Arc<PerKey>>` holds one
//! mutex per live lock pointer; the outer `Mutex<HashMap<_, _>>`
//! serialises registry access, which is off the hot path once a lock
//! is already in the map.
//!
//! Debug counters (`LOCKS` / `UNLOCKS`) are preserved so the existing
//! balance test in `axle_codegen` still works — every
//! `synchronized` entry still calls exactly one lock and one unlock.

use parking_lot::lock_api::RawMutex as _;
use parking_lot::{Mutex, RawMutex};
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};

/// Debug counter: total `axle_mutex_lock` calls. One per
/// `synchronized` entry, regardless of whether the call blocks.
static LOCKS: AtomicU64 = AtomicU64::new(0);
/// Debug counter: total `axle_mutex_unlock` calls. Must equal
/// `LOCKS` at program exit in a well-formed Axle program.
static UNLOCKS: AtomicU64 = AtomicU64::new(0);

/// Per-lock state. `raw` serialises inter-thread acquisition;
/// `owner_tid` + `reentries` implement the re-entrance accounting
/// so a single owner can re-lock without dead-locking against
/// itself.
struct PerKey {
    raw: RawMutex,
    /// Non-zero "axle thread id" of the current owner, or `0` when
    /// no one holds the lock. See [`axle_thread_id`] for how the
    /// ids are minted — we don't use `std::thread::ThreadId` because
    /// it's opaque (no stable integer extractor on stable Rust).
    owner_tid: AtomicU64,
    /// Number of outstanding re-entrant acquisitions from the owner.
    /// Strictly positive while `raw` is held.
    reentries: AtomicU32,
}

impl PerKey {
    fn new() -> Self {
        Self {
            raw: RawMutex::INIT,
            owner_tid: AtomicU64::new(0),
            reentries: AtomicU32::new(0),
        }
    }
}

static KEYS: OnceLock<Mutex<HashMap<usize, Arc<PerKey>>>> = OnceLock::new();

fn keys() -> &'static Mutex<HashMap<usize, Arc<PerKey>>> {
    KEYS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Mint a stable non-zero id for the current thread.
///
/// `std::thread::ThreadId` is opaque; its `as_u64` accessor isn't
/// stable yet. Using a thread-local counter gives each thread a
/// distinct non-zero id that survives for its lifetime — enough to
/// key re-entrance. The `1..` range lets `0` mean "no owner".
fn axle_thread_id() -> u64 {
    thread_local! {
        static TID: u64 = {
            static NEXT: AtomicU64 = AtomicU64::new(1);
            NEXT.fetch_add(1, Ordering::Relaxed)
        };
    }
    TID.with(|v| *v)
}

/// Acquire the lock associated with `lock_ptr`. Blocks the current
/// thread until it becomes available. Re-entrant: the same thread
/// may lock the same key recursively without deadlocking.
///
/// # Safety
/// `lock_ptr` is used as an opaque key. It need not dereference.
#[no_mangle]
pub unsafe extern "C" fn axle_mutex_lock(lock_ptr: *const c_void) {
    let key = lock_ptr as usize;
    LOCKS.fetch_add(1, Ordering::Relaxed);

    let entry = {
        let mut map = keys().lock();
        map.entry(key)
            .or_insert_with(|| Arc::new(PerKey::new()))
            .clone()
    };

    let tid = axle_thread_id();
    if entry.owner_tid.load(Ordering::Acquire) == tid {
        entry.reentries.fetch_add(1, Ordering::Relaxed);
        return;
    }
    // Slow path: contend for the raw mutex, then record ownership.
    entry.raw.lock();
    entry.owner_tid.store(tid, Ordering::Release);
    entry.reentries.store(1, Ordering::Relaxed);
}

/// Release the lock for `lock_ptr`. The caller must have previously
/// acquired it via [`axle_mutex_lock`] from the same thread; an
/// unbalanced unlock is a `debug_assert!` failure.
///
/// # Safety
/// `lock_ptr` must match a prior `axle_mutex_lock(lock_ptr)` call
/// from the current thread.
#[no_mangle]
pub unsafe extern "C" fn axle_mutex_unlock(lock_ptr: *const c_void) {
    let key = lock_ptr as usize;
    UNLOCKS.fetch_add(1, Ordering::Relaxed);

    let entry = {
        let map = keys().lock();
        match map.get(&key) {
            Some(e) => e.clone(),
            None => {
                // Can't `debug_assert!` here — we're inside an
                // `extern "C"` fn and a panic can't unwind across
                // the FFI boundary on MSVC (the runtime aborts with
                // STATUS_STACK_BUFFER_OVERRUN). Stderr + no-op is
                // the only observable option.
                eprintln!(
                    "axle_mutex_unlock: no matching lock for ptr {key:#x}"
                );
                return;
            }
        }
    };

    let tid = axle_thread_id();
    if entry.owner_tid.load(Ordering::Acquire) != tid {
        eprintln!(
            "axle_mutex_unlock: unlock called by non-owner for ptr {key:#x}"
        );
        return;
    }
    let prev = entry.reentries.fetch_sub(1, Ordering::AcqRel);
    if prev == 1 {
        entry.owner_tid.store(0, Ordering::Release);
        // SAFETY: `raw` was acquired earlier in `axle_mutex_lock`
        // (slow path) from this thread — see the paired balancing
        // test. `RawMutex::unlock` is unsafe because it requires a
        // prior `lock` on the same thread; that invariant holds.
        entry.raw.unlock();
    }
}

/// Reset the debug counters and drop the registry. Exposed for
/// tests only.
#[doc(hidden)]
pub fn __reset_counters_for_tests() {
    LOCKS.store(0, Ordering::Relaxed);
    UNLOCKS.store(0, Ordering::Relaxed);
    if let Some(map) = KEYS.get() {
        map.lock().clear();
    }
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
    use std::sync::Arc as StdArc;
    use std::sync::Barrier;
    use std::thread;
    use std::time::{Duration, Instant};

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
    fn reentrant_from_same_thread_does_not_deadlock() {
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

    /// Two threads racing on the same key: thread B can't acquire
    /// while thread A holds the lock, and grabs it immediately
    /// after A releases.
    #[test]
    fn second_thread_blocks_until_owner_releases() {
        with_fresh_state(|| {
            let ptr_addr = 0x4000usize;
            let gate = StdArc::new(Barrier::new(2));
            let gate_a = gate.clone();
            let gate_b = gate.clone();

            // Thread A: acquires, parks for 100 ms, releases.
            let a = thread::spawn(move || unsafe {
                let ptr = ptr_addr as *const c_void;
                axle_mutex_lock(ptr);
                gate_a.wait(); // hand off: B may now attempt to lock
                thread::sleep(Duration::from_millis(100));
                axle_mutex_unlock(ptr);
            });

            // Thread B: waits for A to own the lock, then attempts
            // to acquire — should block for roughly the remainder of
            // A's 100 ms sleep.
            let b = thread::spawn(move || unsafe {
                gate_b.wait(); // A is now the owner
                let ptr = ptr_addr as *const c_void;
                let t0 = Instant::now();
                axle_mutex_lock(ptr);
                let waited = t0.elapsed();
                axle_mutex_unlock(ptr);
                waited
            });

            a.join().unwrap();
            let waited = b.join().unwrap();
            // Allow some slack for scheduling jitter; requiring
            // > 20 ms is enough to prove the lock blocked without
            // making the test flaky.
            assert!(
                waited >= Duration::from_millis(20),
                "thread B should have blocked for at least ~20 ms, waited {:?}",
                waited
            );
        });
    }
}
