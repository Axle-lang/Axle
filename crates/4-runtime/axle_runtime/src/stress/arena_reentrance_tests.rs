//! Concurrency fixture: the arena's single-mutator borrow.
//!
//! # Invariants it holds
//!
//! 1. A destructor the arena has registered may itself allocate in that arena.
//!    Every rewind and every `free_all` runs its finalizers **outside** the
//!    borrow it takes to reach the state, so a `drop()` that formats a message —
//!    or builds a temporary object — is legal rather than the re-entrancy the
//!    arena's own guard aborts on.
//! 2. The arena belongs to the **execution context**, not the process. Two
//!    threads may allocate at the same time without ever being handed the same
//!    bytes.
//!
//! # The failure it catches
//!
//! For the first: a finalizer run under the borrow, which the debug guard turns
//! into an immediate abort — and which in a release build would be two live
//! `&mut ArenaState` at once. For the second: an arena state shared by the
//! threads of a process, where two concurrent allocations bump one cursor and
//! the second thread's bytes land on the first thread's object.
//!
//! The second half is `#[ignore]`d, for the reason the stress module header
//! gives.

use core::sync::atomic::{AtomicUsize, Ordering};
use std::thread;

use crate::arena::{
    axle_arena_allocate, axle_arena_finalizers_len, axle_arena_free_all, axle_arena_push_finalizer,
};

/// Contexts in the isolation half.
const CONTEXTS: usize = 8;

/// Allocation rounds each context runs.
const ROUNDS: usize = 64;

/// Bytes per round, so the read-back has something to disagree about.
const BLOCK: usize = 64;

/// How many finalizers ran.
static FINALIZED: AtomicUsize = AtomicUsize::new(0);

/// How many of those allocated in the arena while running.
static ALLOCATED_INSIDE: AtomicUsize = AtomicUsize::new(0);

/// A destructor that allocates in the very arena that called it.
///
/// The parameter is deliberately unused: what the fixture is about is the
/// allocation, and touching the object would make a failure look like a bad
/// pointer instead of a re-entered borrow.
extern "C" fn finalizer_that_allocates(_object: *mut u8) {
    let fresh = axle_arena_allocate(24);
    if !fresh.is_null() {
        // SAFETY: `fresh` is a 24-byte arena allocation this call just made,
        // and nothing else names it yet.
        unsafe { core::ptr::write_bytes(fresh, 0xA5, 24) };
        ALLOCATED_INSIDE.fetch_add(1, Ordering::Relaxed);
    }
    FINALIZED.fetch_add(1, Ordering::Relaxed);
}

/// A finalizer runs outside the state borrow, so it may allocate.
///
/// In a debug build the arena's own re-entrance guard is live, so a finalizer
/// run under the borrow aborts here rather than passing quietly — which is what
/// makes this test able to fail for its own reason instead of on a wrong value.
#[test]
fn test_a_finalizer_that_allocates_does_not_re_enter_the_state_borrow() {
    // Start from a drained arena: the harness reuses worker threads, and a
    // finalizer some earlier test left registered would run in this one's
    // place.
    axle_arena_free_all();
    assert_eq!(
        axle_arena_finalizers_len(),
        0,
        "the arena still held a finalizer after being freed whole"
    );
    FINALIZED.store(0, Ordering::Relaxed);
    ALLOCATED_INSIDE.store(0, Ordering::Relaxed);

    let mut object = 0u8;
    axle_arena_push_finalizer(&mut object, finalizer_that_allocates);
    assert_eq!(
        axle_arena_finalizers_len(),
        1,
        "the registration did not land"
    );

    axle_arena_free_all();

    assert_eq!(
        FINALIZED.load(Ordering::Relaxed),
        1,
        "the registered destructor never ran"
    );
    assert_eq!(
        ALLOCATED_INSIDE.load(Ordering::Relaxed),
        1,
        "the destructor ran but its own allocation did not happen"
    );
    assert_eq!(
        axle_arena_finalizers_len(),
        0,
        "a destructor that has run must be gone, or the next free runs it twice"
    );
}

/// Two contexts allocating at once never see each other's bytes.
///
/// Each context fills the block it was handed with its own byte, lets the
/// scheduler run something else, then reads the block back. A shared arena state
/// hands the second context an address inside the first one's object, so at
/// least one context reads back a byte it never wrote — and the assertion names
/// which.
#[test]
#[ignore = "runs a context per thread with many rounds; run with --ignored"]
fn test_a_context_never_reads_back_another_context_s_bytes() {
    let contexts: Vec<_> = (0..CONTEXTS)
        .map(|context| {
            thread::spawn(move || {
                // Non-zero, and different per context, so a stale arena byte
                // cannot pass for this context's own.
                let tag = 0x80 | (context as u8 & 0x7F);
                for round in 0..ROUNDS {
                    let block = axle_arena_allocate(BLOCK);
                    assert!(
                        !block.is_null(),
                        "context {}, round {}: the arena refused an allocation",
                        context,
                        round
                    );
                    // SAFETY: a BLOCK-byte arena allocation nobody else names.
                    unsafe { core::ptr::write_bytes(block, tag, BLOCK) };

                    // Widen the window between the write and the read: another
                    // context allocating into the same bytes needs somewhere to
                    // land.
                    thread::yield_now();

                    // SAFETY: as above — the block is this context's and live.
                    let clobbered = unsafe { (0..BLOCK).any(|offset| *block.add(offset) != tag) };
                    assert!(
                        !clobbered,
                        "context {}, round {}: its own block reads back as another \
                         context's — two contexts were handed the same memory",
                        context, round
                    );

                    axle_arena_free_all();
                }
                ROUNDS
            })
        })
        .collect();

    let mut rounds = 0;
    for context in contexts {
        rounds += context.join().expect("an arena context");
    }
    assert_eq!(
        rounds,
        CONTEXTS * ROUNDS,
        "not every context ran every round, so this proves nothing"
    );
}
