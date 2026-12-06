//! Tests of the `synchronized` registry and its three C entries.

use core::ffi::c_void;
use core::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc as StdArc, Mutex as StdMutex};
use std::thread;
use std::time::{Duration, Instant};

use crate::marshal::AxleException;
use crate::refusal::{self, Door, Refusal};

use super::registry::{KEYS, LOCKS, MUTEX_SHARD_COUNT, SPARE_LOCKS_PER_SHARD, UNLOCKS};
use super::{axle_mutex_destroy, axle_mutex_lock, axle_mutex_unlock};

/// The current registry size, summed across all shards.
fn registry_len() -> usize {
    KEYS.shards.iter().map(|s| s.lock().map.len()).sum()
}

/// The spare locks kept for reuse, summed across all shards.
fn spare_len() -> usize {
    KEYS.shards.iter().map(|s| s.lock().spare.len()).sum()
}

/// Zero the balance counters and empty the registry. A key evicted while held
/// is re-created unlocked by the next acquirer, losing its exclusion, so this
/// belongs to tests that hold nothing.
fn reset_counters() {
    LOCKS.store(0, Ordering::Relaxed);
    UNLOCKS.store(0, Ordering::Relaxed);
    for shard in &KEYS.shards {
        let mut shard = shard.lock();
        shard.map.clear();
        shard.spare.clear();
    }
}

fn locks_count() -> u64 {
    LOCKS.load(Ordering::Relaxed)
}

fn unlocks_count() -> u64 {
    UNLOCKS.load(Ordering::Relaxed)
}

/// Serialises this module's tests: they all reset the process-global
/// registry and counters, which a parallel neighbour would clear mid-test.
static TEST_LOCK: StdMutex<()> = StdMutex::new(());

fn with_fresh_state(f: impl FnOnce()) {
    // Hold the guard for the entire test body so concurrent
    // tests can't observe partial state.
    let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    reset_counters();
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

/// A destroy that finds the key still acquired leaves the entry in place: the
/// holder's unlock is what evicts it, and an entry removed from under a holder
/// would make that unlock raise and the next acquirer walk past the exclusion.
#[test]
fn test_destroy_while_held_keeps_the_hold_until_its_unlock() {
    with_fresh_state(|| {
        let ptr = 0x5200 as *const c_void;
        AxleException::reset_last_raised();
        unsafe {
            axle_mutex_lock(ptr);
            axle_mutex_destroy(ptr);
            assert_eq!(registry_len(), 1, "destroy removed a held lock");
            axle_mutex_unlock(ptr);
        }
        assert!(
            AxleException::last_raised().is_none(),
            "the holder's unlock found no lock after a destroy"
        );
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
