//! Integration smoke test for the arena allocator's legacy
//! single-call path (`axle_arena_allocate` / `axle_arena_free_all`).
//!
//! Bootstraps the `tests/` harness for `axle_runtime` and exercises
//! the arena from outside the crate — the unit tests live inside
//! `src/arena.rs` and reach private state, so an external entry
//! point is the right place to lock the *public* ABI surface that
//! codegen-emitted IR calls into.

/// The reactor's archive, for this test binary.
///
/// It links `axle_runtime`'s rlib, whose object carries `axle_reactor_*` as
/// undefined symbols — the event queue is reached across the C boundary. A
/// test binary has no compiler to put `libaxle_reactor.a` on its link line,
/// so it names the crate here: as `_`, because nothing is imported from it,
/// and without this line rustc drops an rlib no Rust item references.
extern crate axle_reactor as _;

use axle_runtime::arena::{axle_arena_allocate, axle_arena_free_all};

/// Multiple small allocations from the legacy path must return
/// distinct, non-null, 16-byte-aligned pointers and survive a
/// `free_all` followed by re-allocation (chunk recycling).
#[test]
fn multi_alloc_then_reset_then_realloc() {
    let mut ptrs = Vec::with_capacity(8);
    for _ in 0..8 {
        let p = axle_arena_allocate(64);
        assert!(!p.is_null(), "axle_arena_allocate(64) returned null");
        assert!(
            (p as usize).is_multiple_of(16),
            "axle_arena_allocate must return 16-byte-aligned pointers; got {:p}",
            p,
        );
        ptrs.push(p);
    }
    // All pointers must be distinct — the bump cursor moves on each
    // call, so aliasing here would mean the cursor regressed.
    for i in 0..ptrs.len() {
        for j in (i + 1)..ptrs.len() {
            assert_ne!(
                ptrs[i], ptrs[j],
                "arena returned aliased pointers at indices {} and {}",
                i, j,
            );
        }
    }

    // Reset returns every chunk to the freelist; subsequent allocs
    // must succeed off recycled chunks. A regression that leaked the
    // chunks (or failed to clear the cursor) would crash or run OOM.
    axle_arena_free_all();
    let p = axle_arena_allocate(64);
    assert!(!p.is_null(), "post-reset allocation returned null");
    axle_arena_free_all();
}

/// `axle_arena_allocate(0)` is the documented null sentinel —
/// callers (codegen, stdlib FFI) rely on the null return to short
/// out their own logic. Locking the contract from the public path.
#[test]
fn zero_size_returns_null() {
    assert!(axle_arena_allocate(0).is_null());
}
