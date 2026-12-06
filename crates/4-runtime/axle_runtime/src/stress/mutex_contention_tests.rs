//! Concurrency fixture: many threads contending on one mutex key.
//!
//! # Invariant it holds
//!
//! A critical section excludes: a plain read-modify-write of one word, done by
//! every thread inside the same lock, loses no update. And the lock is
//! **recursive but not shared**: a thread that takes it twice keeps every other
//! thread out until it releases it twice.
//!
//! # The failure it catches
//!
//! A registry that hands two threads the same key's lock — they then interleave
//! and the read-modify-write drops updates, silently, with the total coming out
//! short. And, on the recursive half, a re-entrancy counter that releases on the
//! *inner* unlock: the outer section then runs with the lock already gone, which
//! on a per-key registry is the same lost update one level up.
//!
//! `#[ignore]`d for the reason the stress module header gives, and one of its
//! own: it reads the process-wide mutex registry the module's own tests clear
//! between cases, and `--ignored` keeps the two off it at the same time.

use core::ffi::c_void;
use core::sync::atomic::{AtomicBool, Ordering};
use core::time::Duration;
use std::thread;

use crate::mutex::{axle_mutex_lock, axle_mutex_unlock};

/// Contenders on the one key.
const THREADS: usize = 16;

/// Read-modify-writes each contender performs.
const INCREMENTS: usize = 128;

/// How long an absence is watched before it is believed. A waiter that *can*
/// get in gets in immediately — the lock is free — so a window of many
/// scheduler round trips is already far longer than the answer takes.
const WINDOW: Duration = Duration::from_millis(50);

/// A word that is not atomic, so a lock that fails to exclude is visible as a
/// total that came out short. An atomic here would hide exactly the defect.
type Counter = u64;

/// Set by the contender of the recursion fixture once it holds the lock.
static ACQUIRED: AtomicBool = AtomicBool::new(false);

/// Every update made inside the critical section survives.
#[test]
#[ignore = "spawns a contender per thread; run with --ignored"]
fn test_concurrent_increments_under_one_key_lose_nothing() {
    let key = Box::into_raw(Box::new(0u64));
    let counter = Box::into_raw(Box::new(0 as Counter));
    let key_addr = key as usize;
    let counter_addr = counter as usize;

    let contenders: Vec<_> = (0..THREADS)
        .map(|_| {
            thread::spawn(move || {
                let key = key_addr as *const c_void;
                let counter = counter_addr as *mut Counter;
                for _ in 0..INCREMENTS {
                    // SAFETY: the key is an opaque address the registry never
                    // dereferences; the counter outlives every contender (all
                    // joined below) and is touched only while the lock is held.
                    unsafe {
                        axle_mutex_lock(key);
                        *counter += 1;
                        axle_mutex_unlock(key);
                    }
                }
            })
        })
        .collect();
    for contender in contenders {
        contender.join().expect("a contender");
    }

    // SAFETY: every contender has been joined, so nothing else holds the
    // address; both blocks came from `Box::into_raw` above.
    unsafe {
        let total = *counter;
        assert_eq!(
            total,
            (THREADS * INCREMENTS) as Counter,
            "the critical section did not exclude: {} of {} updates survived",
            total,
            THREADS * INCREMENTS
        );
        drop(Box::from_raw(counter));
        drop(Box::from_raw(key));
    }
}

/// A second acquisition by the owner keeps every other thread out until the
/// outermost release.
#[test]
#[ignore = "holds a key across a watched absence; run with --ignored"]
fn test_a_recursive_lock_keeps_another_thread_out_until_the_outermost_release() {
    let key = Box::into_raw(Box::new(0u64));
    let key_addr = key as usize;
    ACQUIRED.store(false, Ordering::Release);

    // SAFETY: the key is an opaque address; both acquisitions are this thread's.
    unsafe {
        axle_mutex_lock(key_addr as *const c_void);
        axle_mutex_lock(key_addr as *const c_void);
    }

    let waiter = thread::spawn(move || {
        let key = key_addr as *const c_void;
        // SAFETY: as above — the key is opaque, and this thread balances its
        // own acquisition.
        unsafe {
            axle_mutex_lock(key);
            ACQUIRED.store(true, Ordering::Release);
            axle_mutex_unlock(key);
        }
    });

    thread::sleep(WINDOW);
    assert!(
        !ACQUIRED.load(Ordering::Acquire),
        "a second thread entered while the owner held the key twice"
    );

    // One release leaves the outer acquisition standing, so the waiter must
    // still be outside.
    // SAFETY: as above.
    unsafe { axle_mutex_unlock(key_addr as *const c_void) };
    thread::sleep(WINDOW);
    assert!(
        !ACQUIRED.load(Ordering::Acquire),
        "the inner release dropped a lock the outer acquisition still held"
    );

    // SAFETY: the last acquisition this thread took.
    unsafe { axle_mutex_unlock(key_addr as *const c_void) };
    waiter.join().expect("the blocked acquirer");
    assert!(
        ACQUIRED.load(Ordering::Acquire),
        "the waiter never acquired the key its owner released"
    );

    // SAFETY: the block came from `Box::into_raw` above and no contender holds
    // the address now.
    unsafe { drop(Box::from_raw(key)) };
}
