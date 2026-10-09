//! Runtime mutex primitives for `synchronized (lock) { ... }` lowering.
//!
//! ## Semantics
//!
//! Per-key **re-entrant** mutex with `synchronized` semantics, owned by the
//! running **task** — or, outside any task, by the thread's own frame
//! ([`crate::wait::Holder`]). The owner can re-enter without waiting; any other
//! holder waits until the owner's reentrance count drops to zero, and waits the
//! way every primitive of this runtime does: a task parks and hands its carrier
//! to the next task, a plain frame drives its loop.
//!
//! Owning by task is not a refinement. A carrier runs many tasks on one
//! thread, so a lock owned by the thread would let a second task of that
//! carrier walk into a critical section the first is parked in — the owner
//! check would read "same thread, re-entrance" — and its unlock would then
//! release the first task's hold. Blocking the thread on contention would be
//! the other failure: the owner, parked on the same carrier, could never run
//! to its unlock.
//!
//! Two `#[no_mangle]` symbols back the codegen:
//!
//! ```text
//!   axle_mutex_lock(lock_ptr)     // may block
//!   axle_mutex_unlock(lock_ptr)
//! ```
//!
//! The `lock_ptr` is an opaque key — the runtime never dereferences it. One
//! lock per live key, in [`MUTEX_SHARD_COUNT`] independent shards
//! ([`crate::shard::index`]), so distinct keys do not serialise behind one
//! registry lock.
//!
//! Debug-only counters (`LOCKS` / `UNLOCKS`, compiled in only under
//! `debug_assertions` or `test`) record that every `synchronized`
//! entry issues exactly one lock and exactly one unlock; the
//! `LOCKS == UNLOCKS` balance is the invariant the module's tests
//! assert. A release build compiles them out entirely, so they add no
//! atomic traffic to the hot path.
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
//!
//! An evicted lock that is free and unshared goes to its shard's few spares,
//! and the next new key takes one: an uncontended `synchronized` neither
//! allocates on entry nor frees on exit.

use std::collections::HashMap;
use std::ffi::c_void;
#[cfg(any(debug_assertions, test))]
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use crate::hash::FxBuildHasher;
use crate::refusal::{self, Door, Refusal};
use crate::sync::Mutex;
use crate::wait::{self, TaskLock};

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

/// A live registry slot: the shared per-key state plus a `refs`
/// liveness count. `refs` is the number of `axle_mutex_lock` calls on
/// this key not yet balanced by an `axle_mutex_unlock`; it is mutated
/// **only** under the registry map lock. When it falls back to zero
/// the slot is evicted, so the map never outgrows the concurrently
/// held lock set.
struct Entry {
    state: Arc<TaskLock>,
    refs: u64,
}

/// Number of independent registry shards. A power of two so
/// [`crate::shard::index`] is a shift, not a modulo. 16 spreads concurrently
/// live *distinct* keys across separate `HashMap`s (and separate
/// [`Mutex`]es) without meaningfully growing per-shard
/// bookkeeping — each shard is still a plain map with the same
/// eviction rule as the unsharded registry.
const MUTEX_SHARD_COUNT: usize = 16;

/// One shard's table, on the crate's seedless hasher rather than on
/// `RandomState`: the key is a heap address this process minted, never
/// anything a program's input reaches, and the seeded default costs an
/// entropy read plus SipHash on a lookup taken at every lock and unlock.
/// The condition under which that trade stops holding is in [`crate::hash`].
type ShardMap = HashMap<usize, Entry, FxBuildHasher>;

/// How many evicted locks a shard keeps for the next key it sees. A design
/// bound: enough that a loop entering one monitor at a time never allocates,
/// small enough that the spares never outweigh the live entries.
const SPARE_LOCKS_PER_SHARD: usize = 4;

/// One shard: its live keys, and the locks evicted free and unshared.
///
/// The spares are what keeps an uncontended `synchronized` off the allocator:
/// every entry on a key nobody holds creates its slot and the matching exit
/// evicts it, so without them each entry would allocate a lock and each exit
/// free it.
struct Shard {
    map: ShardMap,
    spare: Vec<Arc<TaskLock>>,
}

impl Shard {
    /// Keep `lock` for reuse when it is free and nobody else holds it: an
    /// evicted entry has no acquisition outstanding, and every share of the
    /// lock is taken under this shard's lock, so a count of one cannot rise.
    fn recycle(&mut self, lock: Arc<TaskLock>) {
        if self.spare.len() < SPARE_LOCKS_PER_SHARD
            && Arc::strong_count(&lock) == 1
            && !lock.is_locked()
        {
            self.spare.push(lock);
        }
    }
}

/// Sharded lock registry: [`MUTEX_SHARD_COUNT`] independent
/// `Mutex<Shard>`s, one contended only by the keys that hash into it.
struct Registry {
    shards: [Mutex<Shard>; MUTEX_SHARD_COUNT],
}

impl Registry {
    /// Built at compile time, so the registry needs no `OnceLock` (see
    /// [`crate::sync`] for why that matters); an empty `HashMap` allocates
    /// nothing until its first insertion.
    const fn new() -> Self {
        Self {
            shards: [const {
                Mutex::new(Shard {
                    map: HashMap::with_hasher(FxBuildHasher::new()),
                    spare: Vec::new(),
                })
            }; MUTEX_SHARD_COUNT],
        }
    }
}

/// Map `key` to its shard. The spread itself — and why a bare `key & mask`
/// would pile a program's addresses into one shard — is
/// [`crate::shard::index`]'s, shared with the runtime's other registry.
fn shard_index(key: usize) -> usize {
    crate::shard::index(key, MUTEX_SHARD_COUNT)
}

static KEYS: Registry = Registry::new();

fn keys(key: usize) -> &'static Mutex<Shard> {
    &KEYS.shards[shard_index(key)]
}

/// Acquire the lock associated with `lock_ptr`, waiting while another holder
/// has it — a task parks, a plain frame drives its loop. Re-entrant: the
/// holder that owns the key may lock it again without waiting.
///
/// The shard lock is taken once: an acquire that finds the key's lock free
/// takes it there and returns, and only a contended one leaves with a share
/// to wait on.
///
/// # Safety
/// `lock_ptr` is used as an opaque key. It need not dereference.
#[no_mangle]
pub unsafe extern "C" fn axle_mutex_lock(lock_ptr: *const c_void) {
    let key = lock_ptr as usize;
    #[cfg(any(debug_assertions, test))]
    LOCKS.fetch_add(1, Ordering::Relaxed);

    let contended = {
        let mut shard = keys(key).lock();
        let Shard { map, spare } = &mut *shard;
        // A fan-out tripwire, not a resource limit: the registry self-evicts.
        debug_assert!(
            map.len() < 65_536,
            "mutex registry shard exceeded 64Ki live entries — runaway concurrent lock fan-out?"
        );
        // Count this acquisition toward the key's liveness *before*
        // releasing the shard lock: a waiter that bumps `refs` here keeps
        // the entry alive across its wait on the lock, so the owner's final
        // unlock cannot evict the slot out from under it.
        let entry = map.entry(key).or_insert_with(|| Entry {
            state: spare.pop().unwrap_or_else(|| Arc::new(TaskLock::new())),
            refs: 0,
        });
        entry.refs = entry.refs.saturating_add(1);
        if entry.state.try_lock() {
            return;
        }
        Arc::clone(&entry.state)
    };
    // Outside the registry lock: the wait may park this task, and every other
    // key of the shard would wait behind it. The registry never closes a lock,
    // so the wait ends only by taking it.
    let _taken = contended.lock();
}

/// Release the lock for `lock_ptr`. An unlock by a holder that does not own
/// the key — another task, a double unlock — raises `IllegalStateException`
/// and releases nothing.
///
/// The release and the liveness count move in one section of the shard lock —
/// the order the acquire takes the two locks in — and the waiter the release
/// owes a wake to is woken after it, so no other key of the shard waits on a
/// cross-thread wake.
///
/// # Safety
/// `lock_ptr` is used as an opaque key. It need not dereference.
#[no_mangle]
pub unsafe extern "C" fn axle_mutex_unlock(lock_ptr: *const c_void) {
    let key = lock_ptr as usize;

    let mut shard = keys(key).lock();
    let Some(entry) = shard.map.get_mut(&key) else {
        // Drop the shard lock before raising — `axle_native_throw` touches
        // thread-local state and must not run while the registry lock is held.
        drop(shard);
        refusal::raise(Door::Synchronized, Refusal::UnknownLock);
        return;
    };
    let Ok(next) = entry.state.release() else {
        drop(shard);
        refusal::raise(Door::Synchronized, Refusal::NotLockHolder);
        return;
    };
    entry.refs = entry.refs.saturating_sub(1);
    if entry.refs == 0 {
        if let Some(evicted) = shard.map.remove(&key) {
            shard.recycle(evicted.state);
        }
    }
    drop(shard);

    // Counted only past the refusal, so the debug balance `LOCKS == UNLOCKS`
    // stays exact after a rejected unlock.
    #[cfg(any(debug_assertions, test))]
    UNLOCKS.fetch_add(1, Ordering::Relaxed);
    wait::wake(next);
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
/// Caller must ensure no holder is mid-`axle_mutex_lock` /
/// `_unlock` on the same key.
#[no_mangle]
pub unsafe extern "C" fn axle_mutex_destroy(lock_ptr: *const c_void) {
    let key = lock_ptr as usize;
    let mut shard = keys(key).lock();
    if let Some(entry) = shard.map.get(&key) {
        // Dev-only: catch destroy-while-held, which would leak the
        // re-entrance state and silently break the next acquire if
        // the same key address gets reused.
        debug_assert!(
            !entry.state.is_locked(),
            "axle_mutex_destroy: lock {:p} is still held",
            lock_ptr,
        );
    }
    shard.map.remove(&key);
}

/// The current registry size, summed across all shards.
///
/// Test-only: a `pub` here would be a symbol the shipped archive carries.
#[cfg(test)]
fn registry_len() -> usize {
    KEYS.shards.iter().map(|s| s.lock().map.len()).sum()
}

/// The spare locks kept for reuse, summed across all shards. Test-only, like
/// [`registry_len`].
#[cfg(test)]
fn spare_len() -> usize {
    KEYS.shards.iter().map(|s| s.lock().spare.len()).sum()
}

/// Reset the debug counters and drop the registry.
///
/// Test-only because it clears every shard: a key evicted while held is
/// re-created unlocked by the next acquirer, losing its exclusion.
#[cfg(test)]
fn __reset_counters_for_tests() {
    #[cfg(any(debug_assertions, test))]
    {
        LOCKS.store(0, Ordering::Relaxed);
        UNLOCKS.store(0, Ordering::Relaxed);
    }
    for shard in &KEYS.shards {
        let mut shard = shard.lock();
        shard.map.clear();
        shard.spare.clear();
    }
}

/// Expose the current lock count for tests / debugging.
///
/// Debug/test only: reads the `LOCKS` counter, which is elided in a
/// release build.
#[cfg(test)]
fn locks_count() -> u64 {
    LOCKS.load(Ordering::Relaxed)
}

/// Expose the current unlock count for tests / debugging.
///
/// Debug/test only: reads the `UNLOCKS` counter, which is elided in a
/// release build.
#[cfg(test)]
fn unlocks_count() -> u64 {
    UNLOCKS.load(Ordering::Relaxed)
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicBool;
    use std::sync::{Arc as StdArc, Mutex as StdMutex};
    use std::thread;
    use std::time::{Duration, Instant};

    use super::*;
    use crate::marshal::AxleException;

    /// Serialises this module's tests: they all reset the process-global
    /// registry and counters, which a parallel neighbour would clear mid-test.
    static TEST_LOCK: StdMutex<()> = StdMutex::new(());

    fn with_fresh_state(f: impl FnOnce()) {
        // Hold the guard for the entire test body so concurrent
        // tests can't observe partial state.
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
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

    /// An uncontended entry reuses the lock the previous exit evicted rather
    /// than allocating one, and the spares stay bounded however many keys
    /// come and go.
    #[test]
    fn test_mutex_uncontended_entry_reuses_an_evicted_lock() {
        with_fresh_state(|| {
            let ptr = 0x6300 as *const c_void;
            unsafe {
                axle_mutex_lock(ptr);
                axle_mutex_unlock(ptr);
            }
            assert_eq!(spare_len(), 1, "the evicted lock was dropped, not kept");
            unsafe { axle_mutex_lock(ptr) };
            assert_eq!(spare_len(), 0, "the entry allocated past a spare");
            unsafe { axle_mutex_unlock(ptr) };
            for i in 0..1_000usize {
                let fresh = (0x20_0000 + i * 8) as *const c_void;
                unsafe {
                    axle_mutex_lock(fresh);
                    axle_mutex_unlock(fresh);
                }
            }
            assert!(spare_len() <= MUTEX_SHARD_COUNT * SPARE_LOCKS_PER_SHARD);
            assert_eq!(registry_len(), 0);
        });
    }

    #[test]
    fn test_mutex_double_unlock_raises() {
        with_fresh_state(|| {
            let ptr = 0x6200 as *const c_void;
            AxleException::reset_last_raised();
            unsafe {
                axle_mutex_lock(ptr);
                axle_mutex_unlock(ptr);
                // Second unlock has no matching live lock: the key was
                // evicted, so the registry lookup misses and raises.
                axle_mutex_unlock(ptr);
            }
            let (_, raised) = AxleException::last_raised()
                .expect("double unlock should raise an IllegalStateException");
            assert_eq!(
                raised,
                refusal::message(Door::Synchronized, Refusal::UnknownLock).as_str()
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
    /// 2. **A doesn't release until B is waiting on the lock.**
    ///    `axle_mutex_lock` bumps `LOCKS` *before* the contended
    ///    wait, so A spin-waits on `locks_count() >= 2`. The
    ///    5 ms sleep then absorbs the HashMap-entry lookup gap
    ///    between the counter bump and the lock's own wait.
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
                // wait on the lock.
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
            // B must have waited on A, not sailed through. The floor is
            // well under A's hold because `thread::sleep` guarantees only a
            // lower bound the platform's timer granularity can undercut; the
            // assertion is that B blocked at all, not for how long.
            assert!(
                waited >= Duration::from_millis(1),
                "thread B should have blocked while A held the mutex, waited {:?}",
                waited
            );
        });
    }

    /// Two tasks of one carrier contend on one key while the owner is parked
    /// inside its critical section: the sibling waits instead of walking in as
    /// a "re-entrance", and the owner's hold is still its own when it resumes.
    ///
    /// Both tasks run on this test's thread, so an owner check by thread
    /// would read the sibling as the owner.
    #[test]
    fn test_synchronized_excludes_a_sibling_task_while_the_owner_is_parked() {
        use std::sync::atomic::AtomicI64;

        use crate::carrier::{axle_await, axle_task_spawn, run_step};
        use crate::channel::{Channel, Received, SendAttempt};

        const KEY: usize = 0x7000;
        static CHANNEL: Channel = Channel::unbounded();
        static INSIDE: AtomicI64 = AtomicI64::new(0);
        static MOST_INSIDE: AtomicI64 = AtomicI64::new(0);

        fn enter() {
            let now = INSIDE.fetch_add(1, Ordering::SeqCst) + 1;
            MOST_INSIDE.fetch_max(now, Ordering::SeqCst);
        }

        extern "C" fn owner_parks_inside(_arg: *mut u8) -> i64 {
            unsafe { axle_mutex_lock(KEY as *const c_void) };
            enter();
            let Received::Value(_) = CHANNEL.recv() else {
                return -1;
            };
            INSIDE.fetch_sub(1, Ordering::SeqCst);
            unsafe { axle_mutex_unlock(KEY as *const c_void) };
            0
        }

        extern "C" fn sibling(_arg: *mut u8) -> i64 {
            unsafe { axle_mutex_lock(KEY as *const c_void) };
            enter();
            INSIDE.fetch_sub(1, Ordering::SeqCst);
            unsafe { axle_mutex_unlock(KEY as *const c_void) };
            0
        }

        with_fresh_state(|| {
            INSIDE.store(0, Ordering::SeqCst);
            MOST_INSIDE.store(0, Ordering::SeqCst);
            let owner = unsafe { axle_task_spawn(owner_parks_inside, std::ptr::null_mut()) };
            assert!(run_step(), "the owner takes the lock and parks inside it");
            let second = unsafe { axle_task_spawn(sibling, std::ptr::null_mut()) };
            assert!(run_step(), "the sibling runs and waits on the lock");
            assert_eq!(
                INSIDE.load(Ordering::SeqCst),
                1,
                "the sibling entered a critical section a parked task holds"
            );
            assert_eq!(CHANNEL.try_send(1), SendAttempt::Sent);
            assert_eq!(unsafe { axle_await(owner) }, 0);
            assert_eq!(unsafe { axle_await(second) }, 0);
            assert_eq!(
                MOST_INSIDE.load(Ordering::SeqCst),
                1,
                "two holders were inside the section at once"
            );
            assert_eq!(locks_count(), unlocks_count(), "every lock was released");
            assert_eq!(registry_len(), 0);
        });
    }

    /// A task that did not take a key cannot release it, even on the thread
    /// whose own frame holds it: the refusal raises, and the frame's hold
    /// survives it.
    #[test]
    fn test_unlock_by_a_task_that_does_not_hold_the_key_raises() {
        use crate::carrier::{axle_await, axle_task_spawn};

        const KEY: usize = 0x7100;

        extern "C" fn stray_unlock(_arg: *mut u8) -> i64 {
            unsafe { axle_mutex_unlock(KEY as *const c_void) };
            // Taken here, so the task finishes clean and its answer is the
            // value it returns rather than the raise.
            let raised = unsafe { crate::exception::axle_has_exception() };
            unsafe { crate::exception::axle_take_exception() };
            i64::from(raised)
        }

        with_fresh_state(|| {
            unsafe { axle_mutex_lock(KEY as *const c_void) };
            let task = unsafe { axle_task_spawn(stray_unlock, std::ptr::null_mut()) };
            assert_eq!(
                unsafe { axle_await(task) },
                1,
                "an unlock by a task that never locked must raise"
            );
            assert_eq!(registry_len(), 1, "the frame's hold is still registered");
            unsafe { axle_mutex_unlock(KEY as *const c_void) };
            assert_eq!(registry_len(), 0);
        });
    }
}
