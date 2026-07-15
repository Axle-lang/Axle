//! Runtime mutex primitives for `synchronized (lock) { ... }` lowering.
//!
//! ## Semantics
//!
//! Per-key **re-entrant** blocking mutex with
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
//! never dereferences it. A `HashMap<usize, Entry>` holds one mutex
//! per live lock pointer. The map is split into
//! [`MUTEX_SHARD_COUNT`] independent `Mutex<HashMap<_, _>>` shards
//! (see [`shard_index`]) so two threads registering/evicting
//! *distinct* keys don't serialise behind one global registry lock;
//! contention on the registry lock itself is off the hot path once a
//! lock is already in its shard's map regardless.
//!
//! Debug-only counters (`LOCKS` / `UNLOCKS`, compiled in only under
//! `debug_assertions` or `test`) record that every `synchronized`
//! entry issues exactly one lock and exactly one unlock; the
//! `LOCKS == UNLOCKS` balance is the invariant the module's tests
//! assert. A release build compiles them out entirely, so they add no
//! atomic traffic to the hot path. They only count the registry-backed
//! path — an elided pair (see below) touches neither the registry nor
//! the counters, which keeps the balance invariant meaningful (it
//! tracks "real" acquisitions, not elided no-ops that never contended
//! anything).
//!
//! ## Mono-thread short-circuit
//!
//! [`axle_thread_spawn`](crate::thread::axle_thread_spawn) flips the
//! process-wide [`threads_spawned`](crate::thread::threads_spawned)
//! flag to `true` (with `Release` ordering) **before** launching the
//! OS thread — the same flag the stdlib's collection handles read to
//! skip their own locking while single-threaded. `axle_mutex_lock`
//! reads it too: while it is still `false`, no second thread can
//! possibly exist to contend `lock_ptr` — a lock taken and released
//! before any thread was ever spawned is uncontended by construction —
//! so the call returns immediately without touching the registry.
//!
//! The subtlety is the **pairing**, not the single call: a
//! `synchronized (g) { … }` block may itself `spawn` in its body, so
//! the flag can flip *between* the block's `lock` and its own
//! `unlock` — the unlock's independent read of `threads_spawned()`
//! would then see `true` and take the registry path, where no entry
//! exists (the lock never created one) and misreport an "unknown
//! mutex key" double-unlock. To keep the pair symmetric regardless of
//! what happens in between, the elision **decision** is made once, at
//! `lock` time, and threaded to the matching `unlock` through a
//! thread-local stack (`ELIDED_STACK`): `synchronized` blocks are
//! lexically nested, so lock/unlock calls on one thread are always
//! LIFO, and popping the stack at `unlock` recovers exactly the
//! decision its matching `lock` made — never the (possibly different)
//! current flag value. An empty pop (only reachable via a codegen bug
//! that unlocks without a matching lock) falls through to the
//! registry path, so the existing "unknown key" diagnostic still
//! catches a genuine mismatch.
//!
//! ## Lifetime of registry entries
//!
//! Each map entry carries a `refs` liveness count: the number of
//! `axle_mutex_lock` calls on that key not yet balanced by an
//! `axle_mutex_unlock`. The final unlock (count back to zero) evicts
//! the entry. The registry is therefore bounded by the number of
//! locks held **concurrently**, not by the total number of distinct
//! lock addresses ever seen — a long-running program that mints fresh
//! monitors does not leak. Debug builds assert against a 64 Ki
//! live-entry cap as a tripwire for a runaway concurrent fan-out.

use parking_lot::lock_api::RawMutex as _;
use parking_lot::{Mutex, RawMutex};
use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};

thread_local! {
    /// Per-activation elision decisions, pushed by `axle_mutex_lock` and
    /// popped by its matching `axle_mutex_unlock` — see the module doc
    /// "Mono-thread short-circuit". `synchronized` blocks nest lexically,
    /// so lock/unlock calls on a single thread are always LIFO and this
    /// stack never needs to be keyed by `lock_ptr`.
    static ELIDED_STACK: RefCell<Vec<bool>> = const { RefCell::new(Vec::new()) };
}

/// Debug counter: total `axle_mutex_lock` calls. One per
/// `synchronized` entry, regardless of whether the call blocks.
///
/// Debug/test only: a release build carries no lock-balance
/// assertions, so the counter (and its atomic traffic) is elided.
#[cfg(any(debug_assertions, test))]
static LOCKS: AtomicU64 = AtomicU64::new(0);
/// Debug counter: total `axle_mutex_unlock` calls. Must equal
/// `LOCKS` at program exit in a well-formed Axle program.
///
/// Debug/test only: elided in a release build alongside `LOCKS`.
#[cfg(any(debug_assertions, test))]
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

/// A live registry slot: the shared per-key state plus a `refs`
/// liveness count. `refs` is the number of `axle_mutex_lock` calls on
/// this key not yet balanced by an `axle_mutex_unlock`; it is mutated
/// **only** under the registry map lock. When it falls back to zero
/// the slot is evicted, so the map never outgrows the concurrently
/// held lock set.
struct Entry {
    state: Arc<PerKey>,
    refs: u64,
}

/// Number of independent registry shards. A power of two so
/// [`shard_index`] is a shift, not a modulo. 16 spreads concurrently
/// live *distinct* keys across separate `HashMap`s (and separate
/// `parking_lot::Mutex`es) without meaningfully growing per-shard
/// bookkeeping — each shard is still a plain map with the same
/// eviction rule as the unsharded registry.
const MUTEX_SHARD_COUNT: usize = 16;

/// Sharded lock registry: [`MUTEX_SHARD_COUNT`] independent
/// `Mutex<HashMap<_, _>>`s, one contended only by the keys that hash
/// into it.
struct Registry {
    shards: [Mutex<HashMap<usize, Entry>>; MUTEX_SHARD_COUNT],
}

impl Registry {
    fn new() -> Self {
        Self {
            shards: std::array::from_fn(|_| Mutex::new(HashMap::new())),
        }
    }
}

/// Map `key` to its shard. Heap addresses used as lock keys are not
/// uniformly distributed in their low bits (allocator alignment packs
/// same-size-class allocations at a constant stride), so a bare
/// `key & mask` would cluster them into one shard; multiplying by the
/// odd 64-bit golden-ratio constant and keeping the top bits (Fibonacci
/// hashing) spreads them instead.
fn shard_index(key: usize) -> usize {
    const SHARD_BITS: u32 = MUTEX_SHARD_COUNT.trailing_zeros();
    let h = (key as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    (h >> (u64::BITS - SHARD_BITS)) as usize
}

static KEYS: OnceLock<Registry> = OnceLock::new();

fn keys(key: usize) -> &'static Mutex<HashMap<usize, Entry>> {
    &KEYS.get_or_init(Registry::new).shards[shard_index(key)]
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
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            // Saturate-then-abort: a wrap past `u64::MAX` would mint `0`,
            // collide with the "no owner" sentinel, and let two threads
            // pretend to own the same lock. Unreachable in practice
            // (would take ~10^11 years at 1 thread/ns) — defensive.
            if id == 0 {
                std::process::abort();
            }
            id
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
    // Mono-thread fast path: while no OS thread has ever been spawned
    // in this process, no other thread can contend `lock_ptr`. The
    // decision is pushed here (not re-derived at unlock) so the pair
    // stays symmetric even if a `spawn` inside the block itself flips
    // the flag before the matching unlock runs — see the module doc.
    let elide = !crate::thread::threads_spawned();
    ELIDED_STACK.with(|s| s.borrow_mut().push(elide));
    if elide {
        return;
    }

    let key = lock_ptr as usize;
    #[cfg(any(debug_assertions, test))]
    LOCKS.fetch_add(1, Ordering::Relaxed);

    let state = {
        let mut map = keys(key).lock();
        // Dev-only cap: trips only on an unrealistically high number of
        // locks held *concurrently* in this one shard — the registry
        // self-evicts on the final unlock, so a fresh-address-minting
        // loop never grows it. Per-shard (not global): with
        // `MUTEX_SHARD_COUNT` shards the process-wide cap is
        // proportionally higher, which is fine — this is a fan-out
        // tripwire, not a hard resource limit.
        debug_assert!(
            map.len() < 65_536,
            "mutex registry shard exceeded 64Ki live entries — runaway concurrent lock fan-out?"
        );
        // Count this acquisition toward the key's liveness *before*
        // releasing the map lock: a waiter that bumps `refs` here keeps
        // the entry alive across its park on `raw`, so the owner's final
        // unlock cannot evict the slot out from under it.
        let entry = map.entry(key).or_insert_with(|| Entry {
            state: Arc::new(PerKey::new()),
            refs: 0,
        });
        entry.refs += 1;
        entry.state.clone()
    };

    let tid = axle_thread_id();
    if state.owner_tid.load(Ordering::Acquire) == tid {
        state.reentries.fetch_add(1, Ordering::Relaxed);
        return;
    }
    // Slow path: contend for the raw mutex, then record ownership.
    state.raw.lock();
    state.owner_tid.store(tid, Ordering::Release);
    state.reentries.store(1, Ordering::Relaxed);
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
    // Recover the matching `axle_mutex_lock`'s elision decision — never
    // re-read `threads_spawned()` here, it may have flipped mid-block
    // (see the module doc). A pop with nothing on the stack only
    // happens via a codegen bug (unlock with no matching lock on this
    // thread); falling through to the registry path preserves the
    // existing "unknown key" diagnostic for that case.
    let elided = ELIDED_STACK.with(|s| s.borrow_mut().pop()).unwrap_or(false);
    if elided {
        return;
    }

    let key = lock_ptr as usize;

    let state = {
        let map = keys(key).lock();
        match map.get(&key) {
            Some(e) => e.state.clone(),
            None => {
                // Drop the map lock before raising — `axle_native_throw`
                // touches thread-local state and must not run while the
                // global registry lock is held.
                drop(map);
                crate::marshal::raise(
                    axle_common::lang::exception_name::ILLEGAL_STATE,
                    "axle_mutex_unlock: unknown mutex key (double-unlock?)",
                );
                return;
            }
        }
    };

    let tid = axle_thread_id();
    if state.owner_tid.load(Ordering::Acquire) != tid {
        crate::marshal::raise(
            axle_common::lang::exception_name::ILLEGAL_STATE,
            "axle_mutex_unlock: unlock called by non-owner thread",
        );
        return;
    }
    // Count the unlock only past the error guards (unknown key /
    // non-owner both return above without releasing a real lock), so the
    // debug balance `LOCKS == UNLOCKS` stays exact after a rejected
    // double-unlock.
    #[cfg(any(debug_assertions, test))]
    UNLOCKS.fetch_add(1, Ordering::Relaxed);
    let prev = state.reentries.fetch_sub(1, Ordering::AcqRel);
    // The non-owner path returned above, so the owner always holds at
    // least one re-entry here; a zero `prev` would mean the counter
    // underflowed (unlock without a matching lock).
    debug_assert!(
        prev >= 1,
        "axle_mutex_unlock: reentries underflow — unlock without a matching lock"
    );
    if prev == 1 {
        state.owner_tid.store(0, Ordering::Release);
        // SAFETY: `raw` was acquired earlier in `axle_mutex_lock`
        // (slow path) from this thread — see the paired balancing
        // test. `RawMutex::unlock` is unsafe because it requires a
        // prior `lock` on the same thread; that invariant holds.
        state.raw.unlock();
    }

    // Drop this acquisition's liveness contribution and evict the slot
    // when the key has no live locks left. Done in its own map-lock
    // section *after* `raw.unlock()` so the registry lock is never held
    // across `raw.unlock` — that ordering (raw inside map) would invert
    // the lock the slow-path acquire takes (map then raw) and risk a
    // deadlock. `state` (a cloned `Arc<PerKey>`) keeps the per-key
    // block alive past the `remove`, so no in-flight op can see a UAF.
    {
        let mut map = keys(key).lock();
        let evict = match map.get_mut(&key) {
            Some(entry) => {
                entry.refs -= 1;
                entry.refs == 0
            }
            None => false,
        };
        if evict {
            map.remove(&key);
        }
    }
}

/// Remove the lock associated with `lock_ptr` from the runtime
/// registry. The registry is self-evicting — the final
/// [`axle_mutex_unlock`] already drops the entry once no live locks
/// remain — so this is a defensive, idempotent removal retained for
/// the runtime ABI: a destroy on an unknown (or already-evicted) key
/// is a silent no-op.
///
/// # Safety
/// `lock_ptr` is used as an opaque key. It need not dereference.
/// Caller must ensure no other thread is mid-`axle_mutex_lock` /
/// `_unlock` on the same key.
#[no_mangle]
pub unsafe extern "C" fn axle_mutex_destroy(lock_ptr: *const c_void) {
    let key = lock_ptr as usize;
    let mut map = keys(key).lock();
    if let Some(entry) = map.get(&key) {
        // Dev-only: catch destroy-while-held, which would leak the
        // re-entrance state and silently break the next acquire if
        // the same key address gets reused.
        debug_assert!(
            entry.state.owner_tid.load(Ordering::Acquire) == 0,
            "axle_mutex_destroy: lock {:p} still held by tid={}",
            lock_ptr,
            entry.state.owner_tid.load(Ordering::Acquire),
        );
    }
    map.remove(&key);
}

/// Expose the current registry size (summed across all shards) for
/// tests / debugging.
#[doc(hidden)]
pub fn registry_len() -> usize {
    KEYS.get()
        .map(|r| r.shards.iter().map(|s| s.lock().len()).sum())
        .unwrap_or(0)
}

/// Reset the debug counters and drop the registry. Exposed for
/// tests only.
#[doc(hidden)]
pub fn __reset_counters_for_tests() {
    #[cfg(any(debug_assertions, test))]
    {
        LOCKS.store(0, Ordering::Relaxed);
        UNLOCKS.store(0, Ordering::Relaxed);
    }
    if let Some(registry) = KEYS.get() {
        for shard in &registry.shards {
            shard.lock().clear();
        }
    }
}

/// Expose the current lock count for tests / debugging.
///
/// Debug/test only: reads the `LOCKS` counter, which is elided in a
/// release build.
#[cfg(any(debug_assertions, test))]
#[doc(hidden)]
pub fn locks_count() -> u64 {
    LOCKS.load(Ordering::Relaxed)
}

/// Expose the current unlock count for tests / debugging.
///
/// Debug/test only: reads the `UNLOCKS` counter, which is elided in a
/// release build.
#[cfg(any(debug_assertions, test))]
#[doc(hidden)]
pub fn unlocks_count() -> u64 {
    UNLOCKS.load(Ordering::Relaxed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicBool;
    use std::sync::{Arc as StdArc, Mutex as StdMutex};
    use std::thread;
    use std::time::{Duration, Instant};

    /// All tests in this module mutate the process-global lock
    /// registry (`KEYS`) and the `LOCKS` / `UNLOCKS` counters via
    /// `__reset_counters_for_tests`. Rust's test runner schedules
    /// tests in parallel by default, so without serialisation a
    /// concurrent neighbour can clear the registry mid-test (→
    /// "no matching lock" on unlock) or reset the counter
    /// underneath a spin-wait (→ infinite freeze). Serialising the
    /// whole module via this lock makes the global-state pattern
    /// safe.
    static TEST_LOCK: StdMutex<()> = StdMutex::new(());

    /// Guarantee the process-wide `threads_spawned()` flag is really
    /// `true` (the real atomic in `crate::thread`, not a per-thread
    /// override) by spawning and joining one trivial OS thread through
    /// the genuine `axle_thread_spawn` entry point. The flag never
    /// clears once set, so this fires at most once per test binary.
    ///
    /// Every existing test in this module asserts genuine
    /// registry-backed behaviour (contention, eviction, counters), some
    /// via raw `std::thread::spawn` — which has no thread-local
    /// override — so the *real* flag, not just a `test_override` on the
    /// calling thread, must read `true` for the mono-thread elision
    /// fast path (see the module doc) to stay out of their way. The
    /// elision path itself is covered separately by the `elided_*`
    /// tests below, which layer a `test_override::force(false)` on top.
    fn ensure_real_multithreaded() {
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| {
            extern "C" fn noop(_: *mut u8) -> i64 {
                0
            }
            unsafe {
                let h = crate::thread::axle_thread_spawn(noop, std::ptr::null_mut());
                crate::thread::axle_thread_await(h);
            }
        });
    }

    fn with_fresh_state(f: impl FnOnce()) {
        // Hold the guard for the entire test body so concurrent
        // tests can't observe partial state.
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        ensure_real_multithreaded();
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
    fn lock_then_unlock_self_evicts_entry() {
        with_fresh_state(|| {
            let ptr = 0x5000 as *const c_void;
            unsafe {
                axle_mutex_lock(ptr);
                assert_eq!(registry_len(), 1);
                axle_mutex_unlock(ptr);
                // The final unlock drops the liveness count to zero, so
                // the slot is evicted without any `axle_mutex_destroy`.
                assert_eq!(registry_len(), 0);
            }
        });
    }

    #[test]
    fn test_mutex_held_lock_keeps_entry() {
        with_fresh_state(|| {
            let a = 0x6000 as *const c_void;
            let b = 0x6008 as *const c_void;
            unsafe {
                axle_mutex_lock(a);
                assert_eq!(registry_len(), 1);
                axle_mutex_lock(b);
                // Both keys held concurrently — neither is evicted.
                assert_eq!(registry_len(), 2);
                axle_mutex_unlock(a);
                assert_eq!(registry_len(), 1);
                axle_mutex_unlock(b);
                assert_eq!(registry_len(), 0);
            }
        });
    }

    #[test]
    fn test_mutex_reentrant_evicts_only_after_final_unlock() {
        with_fresh_state(|| {
            let ptr = 0x6100 as *const c_void;
            unsafe {
                axle_mutex_lock(ptr);
                axle_mutex_lock(ptr);
                assert_eq!(registry_len(), 1);
                axle_mutex_unlock(ptr);
                // One acquisition still outstanding — entry stays.
                assert_eq!(registry_len(), 1);
                axle_mutex_unlock(ptr);
                assert_eq!(registry_len(), 0);
            }
        });
    }

    #[test]
    fn test_mutex_fresh_address_loop_stays_bounded() {
        with_fresh_state(|| {
            // A long-running program minting fresh monitors: each is
            // locked then unlocked, so the registry self-evicts and
            // never approaches the 64 Ki debug cap.
            for i in 0..100_000usize {
                let ptr = (0x10_0000 + i * 8) as *const c_void;
                unsafe {
                    axle_mutex_lock(ptr);
                    axle_mutex_unlock(ptr);
                }
            }
            assert_eq!(registry_len(), 0);
        });
    }

    #[test]
    fn test_mutex_double_unlock_raises() {
        with_fresh_state(|| {
            let ptr = 0x6200 as *const c_void;
            crate::marshal::AxleException::reset_last_raised();
            unsafe {
                axle_mutex_lock(ptr);
                axle_mutex_unlock(ptr);
                // Second unlock has no matching live lock: the key was
                // evicted, so the registry lookup misses and raises.
                axle_mutex_unlock(ptr);
            }
            let raised = crate::marshal::AxleException::last_raised();
            assert!(
                raised.is_some(),
                "double unlock should raise an IllegalStateException"
            );
            assert_eq!(registry_len(), 0);
        });
    }

    #[test]
    fn destroy_on_unknown_key_is_noop() {
        with_fresh_state(|| {
            let ptr = 0x5100 as *const c_void;
            unsafe {
                axle_mutex_destroy(ptr);
                axle_mutex_destroy(ptr);
            }
            assert_eq!(registry_len(), 0);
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
    ///
    /// Synchronisation has two halves:
    ///
    /// 1. **B doesn't attempt the lock until A is the confirmed
    ///    owner.** Without this guard the thread-spawn race could
    ///    schedule B first; B would lock+unlock instantly (no
    ///    contention), and A's later spin-wait on `locks_count()`
    ///    would observe count=2 immediately.
    /// 2. **A doesn't release until B is parked on `raw.lock()`.**
    ///    `axle_mutex_lock` bumps `LOCKS` *before* the contended
    ///    raw call, so A spin-waits on `locks_count() >= 2`. The
    ///    5 ms sleep then absorbs the HashMap-entry lookup gap
    ///    between the counter bump and `entry.raw.lock()`.
    ///
    /// `with_fresh_state` resets `LOCKS` to 0 before the body and
    /// the module-wide `TEST_LOCK` keeps neighbouring tests from
    /// touching it during the run.
    #[test]
    fn second_thread_blocks_until_owner_releases() {
        with_fresh_state(|| {
            let ptr_addr = 0x4000usize;
            let a_holds = StdArc::new(AtomicBool::new(false));
            let a_holds_a = a_holds.clone();
            let a_holds_b = a_holds.clone();

            let a = thread::spawn(move || unsafe {
                let ptr = ptr_addr as *const c_void;
                axle_mutex_lock(ptr);
                a_holds_a.store(true, Ordering::Release);
                // Wait for B's `axle_mutex_lock` to bump the
                // counter; the 5 ms sleep absorbs the gap to its
                // `raw.lock()` call.
                while locks_count() < 2 {
                    thread::yield_now();
                }
                thread::sleep(Duration::from_millis(5));
                axle_mutex_unlock(ptr);
            });

            let b = thread::spawn(move || unsafe {
                while !a_holds_b.load(Ordering::Acquire) {
                    thread::yield_now();
                }
                let ptr = ptr_addr as *const c_void;
                let t0 = Instant::now();
                axle_mutex_lock(ptr);
                let waited = t0.elapsed();
                axle_mutex_unlock(ptr);
                waited
            });

            a.join().unwrap();
            let waited = b.join().unwrap();
            // After A's 5 ms hold, B's wait must be observable.
            // The 1 ms floor absorbs Windows timer resolution
            // (`thread::sleep(5ms)` can return after as little as
            // ~1 ms when the host's high-resolution timer is off).
            assert!(
                waited >= Duration::from_millis(1),
                "thread B should have blocked while A held the mutex, waited {:?}",
                waited
            );
        });
    }

    /// While `threads_spawned()` reads `false` (forced here — see
    /// `ensure_real_multithreaded`, the *real* flag is permanently `true`
    /// in this test binary), lock/unlock must be a full no-op: the
    /// registry is never touched and the debug counters never move.
    #[test]
    fn elided_lock_unlock_is_full_noop_when_single_threaded() {
        with_fresh_state(|| {
            let _g = crate::thread::test_override::force(false);
            let ptr = 0x7000 as *const c_void;
            unsafe {
                axle_mutex_lock(ptr);
                assert_eq!(registry_len(), 0, "elided lock must not register");
                assert_eq!(locks_count(), 0, "elided lock must not count");
                axle_mutex_unlock(ptr);
                assert_eq!(registry_len(), 0);
                assert_eq!(unlocks_count(), 0, "elided unlock must not count");
            }
        });
    }

    /// Nested `synchronized` blocks, all elided, unwind in the same
    /// LIFO order they were entered — the per-activation stack must
    /// never cross-pair an inner unlock with an outer lock's slot.
    #[test]
    fn elided_nested_blocks_unwind_in_lifo_order() {
        with_fresh_state(|| {
            let _g = crate::thread::test_override::force(false);
            let a = 0x7200 as *const c_void;
            let b = 0x7208 as *const c_void;
            unsafe {
                axle_mutex_lock(a);
                axle_mutex_lock(b);
                axle_mutex_unlock(b);
                axle_mutex_unlock(a);
            }
            assert_eq!(registry_len(), 0);
        });
    }

    /// The race this module's mono-thread short-circuit must not lose
    /// to: a `synchronized` block entered before any thread exists
    /// (elided) whose body itself spawns a thread — flipping
    /// `threads_spawned()` to `true` before the block's own `unlock`
    /// runs. The unlock must still be recognised as elided (popped from
    /// the per-activation stack, not re-derived from the now-`true`
    /// flag), or it would misreport an "unknown mutex key" double-unlock
    /// on a perfectly well-formed program.
    #[test]
    fn elided_lock_survives_a_spawn_before_its_matching_unlock() {
        with_fresh_state(|| {
            let outer = 0x7100 as *const c_void;
            let inner = 0x7108 as *const c_void;

            let _pre_spawn = crate::thread::test_override::force(false);
            unsafe {
                axle_mutex_lock(outer);
            }
            assert_eq!(registry_len(), 0, "elided lock must not register outer");

            // Simulate the flag flipping mid-block, exactly as a real
            // `spawn` call would on this same thread. Kept alive
            // through the outer unlock below — a real flip never
            // reverts.
            let _post_spawn = crate::thread::test_override::force(true);

            // A fresh activation entered after the flip takes the real,
            // registry-backed path — proving the flip is genuinely
            // visible to new lock/unlock pairs.
            unsafe {
                axle_mutex_lock(inner);
                assert_eq!(registry_len(), 1);
                axle_mutex_unlock(inner);
                assert_eq!(registry_len(), 0);
            }

            // The OUTER block's unlock must still be treated as elided.
            crate::marshal::AxleException::reset_last_raised();
            unsafe {
                axle_mutex_unlock(outer);
            }
            assert!(
                crate::marshal::AxleException::last_raised().is_none(),
                "an elided lock's matching unlock must not raise, even after \
                 threads_spawned() flips in between"
            );
            assert_eq!(registry_len(), 0);
        });
    }
}
