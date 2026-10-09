//! Concurrency fixture: many threads releasing the last strong reference to one
//! shared block at the same instant.
//!
//! # Invariant it holds
//!
//! Of N single decrements on a block held N times, **exactly one** reports the
//! last drop — the signal that tells its caller to run the destructor and then
//! release the block.
//!
//! # The failure it catches
//!
//! Two ways, and they are opposites:
//!
//! - **two reports** — a count read and written without an atomic, so two
//!   threads both see the last reference and both run the destructor: a double
//!   free, which the allocator turns into a corrupt heap at some later,
//!   unrelated allocation;
//! - **no report** — a lost update, so no thread ever sees the last reference
//!   and the block and its destructor are never released: a leak the program
//!   cannot even see, since nothing in the language owns it any more.
//!
//! `#[ignore]`d for the reason the stress module header gives: a thread per
//! owner, many rounds over.

use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Barrier,
};
use std::thread;

use crate::refcount::{
    axle_refcount_decrement, axle_refcount_increment, axle_shared_alloc, axle_shared_free,
};
use crate::shared_obj::{Header, HEADER_SIZE};

/// Owners per round: enough that the decrements overlap, few enough that the
/// round stays cheap.
const OWNERS: usize = 16;

/// Rounds: the property is a race, so one round proves nothing. Each round is a
/// fresh block, so a lost update in one is not masked by the next.
const ROUNDS: usize = 32;

/// The strong count of the block whose user pointer is `user_ptr`.
fn strong_of(user_ptr: *mut u8) -> u32 {
    // SAFETY: `user_ptr` came from `axle_shared_alloc`, whose 16-byte header
    // sits immediately before the user data — the module owning the allocator
    // states the layout, and the block is still alive at every call site here.
    unsafe {
        (*(user_ptr.sub(HEADER_SIZE) as *const Header))
            .strong
            .load(Ordering::Acquire)
    }
}

/// The last-drop signal must be reported once per block, no matter how many
/// owners release at once.
#[test]
#[ignore = "spawns a thread per owner; run with --ignored"]
fn test_one_of_many_concurrent_owners_reports_the_last_strong_drop() {
    for round in 0..ROUNDS {
        let block = axle_shared_alloc(32);
        assert!(!block.is_null(), "round {round}: the allocation failed");
        // One initial owner, plus an increment per extra owner: OWNERS holders.
        for _ in 0..OWNERS - 1 {
            axle_refcount_increment(block);
        }
        assert_eq!(
            strong_of(block),
            OWNERS as u32,
            "round {round}: the block is not held by every owner that will release it"
        );

        let address = block as usize;
        let reports = AtomicUsize::new(0);
        let released = AtomicUsize::new(0);
        // Every owner leaves the same barrier, so the decrements land together
        // rather than a thread at a time — a staggered run would exercise the
        // atomic and never the race.
        let barrier = Barrier::new(OWNERS + 1);

        thread::scope(|scope| {
            for _ in 0..OWNERS {
                scope.spawn(|| {
                    let ptr = address as *mut u8;
                    barrier.wait();
                    // SAFETY: the block outlives every owner — the scope joins
                    // them all before the release below.
                    let last = axle_refcount_decrement(ptr);
                    released.fetch_add(1, Ordering::Relaxed);
                    if last == 1 {
                        reports.fetch_add(1, Ordering::Relaxed);
                    }
                });
            }
            barrier.wait();
        });

        assert_eq!(
            released.load(Ordering::Relaxed),
            OWNERS,
            "round {round}: not every owner ran, so this round proves nothing"
        );
        assert_eq!(
            reports.load(Ordering::Relaxed),
            1,
            "round {round}: the last strong drop was reported {} times, not once — \
             a second report runs the destructor twice",
            reports.load(Ordering::Relaxed)
        );
        assert_eq!(
            strong_of(block),
            0,
            "round {round}: the count did not reach zero on the last release"
        );

        axle_shared_free(block);
    }
}
