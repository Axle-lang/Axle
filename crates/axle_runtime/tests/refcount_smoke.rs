//! Integration smoke test for the shared refcount ABI
//! (`axle_shared_alloc` + `axle_refcount_increment` +
//! `axle_refcount_decrement` + `axle_shared_free`).
//!
//! Exercises the *public* ABI from outside the crate — the unit
//! tests in `src/refcount.rs` cover the happy path through 1
//! increment / 1 decrement; this one walks the count through 100
//! increments and verifies that only the LAST decrement (count
//! reaches zero) signals the drop.

use axle_runtime::refcount::{
    axle_refcount_decrement, axle_refcount_increment, axle_shared_alloc, axle_shared_free,
};

#[test]
fn one_drop_signal_at_count_zero() {
    let size = 64;
    let p = axle_shared_alloc(size);
    assert!(!p.is_null(), "axle_shared_alloc returned null");

    // Bump the count to 101 (1 from alloc + 100 increments).
    for _ in 0..100 {
        axle_refcount_increment(p);
    }

    // The first 100 decrements bring count back down to 1 — none
    // should signal drop.
    for i in 0..100 {
        let signaled = axle_refcount_decrement(p);
        assert_eq!(
            signaled, 0,
            "decrement #{} signalled drop while count was still > 1",
            i,
        );
    }

    // The 101st decrement crosses the zero threshold — drop fires.
    assert_eq!(
        axle_refcount_decrement(p),
        1,
        "final decrement (count 1 → 0) failed to signal drop",
    );

    // Only the drop signal authorises freeing; releasing here
    // mirrors what codegen emits at the destructor exit.
    axle_shared_free(p, size);
}
