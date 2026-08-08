//! [`ScopedCacheSet`] — invalidation by declared scope, and the counter
//! that makes the registration testable.
//!
//! Every assertion here is written the way the doctrine requires of a cache
//! flush: **seed first, assert non-empty, then flush**. An emptiness
//! assertion on a cache that was never filled holds over an invalidation
//! that does nothing at all, which is how a flush list loses a cache without
//! any test noticing.

use std::collections::HashMap;

use crate::dense_map::DenseMap;
use crate::scoped_cache::{BlockScoped, CacheScope, FnScoped, ScopedCache, ScopedCacheSet};

/// A back-end's per-function cache group, in miniature: two block-scoped
/// caches of different container types and one function-scoped cache.
/// `Default` derives through the wrappers, which is what keeps the wrapping
/// free at the adoption site.
#[derive(Default)]
struct Caches {
    loads: BlockScoped<HashMap<u32, u64>>,
    addresses: BlockScoped<DenseMap<u64>>,
    dominating: FnScoped<HashMap<u32, u64>>,
}

impl Caches {
    /// Put one real entry in each cache.
    fn seed(&mut self) {
        self.loads.insert(1, 10);
        self.addresses.insert(2, 20);
        self.dominating.insert(3, 30);
    }

    /// Register every cache. The one list that survives — and the one
    /// [`ScopedCacheSet::registered`] pins.
    fn set(&mut self) -> ScopedCacheSet<'_> {
        let mut set = ScopedCacheSet::new();
        set.add(&mut self.loads)
            .add(&mut self.addresses)
            .add(&mut self.dominating);
        set
    }
}

/// A block change drops the block-scoped entries and keeps the
/// function-scoped one — re-earning a dominator-stable value at every block
/// boundary is pure loss.
#[test]
fn test_rotate_for_new_block_clears_block_scope_and_keeps_function_scope() {
    let mut caches = Caches::default();
    caches.seed();
    {
        let mut set = caches.set();
        assert_eq!(
            set.registered(),
            3,
            "every cache must be registered — an unregistered one is never flushed"
        );
        assert_eq!(
            set.live_entries(),
            3,
            "test setup: each cache must hold an entry before the rotation"
        );

        set.rotate_for_new_block();
        assert_eq!(
            set.live_entries(),
            1,
            "only the function-scoped entry may survive a block change"
        );
    }
    assert!(caches.loads.is_empty(), "the block-scoped map was flushed");
    assert!(
        caches.addresses.is_empty(),
        "the block-scoped dense map was flushed"
    );
    assert_eq!(
        caches.dominating.get(&3),
        Some(&30),
        "the function-scoped entry must still be readable, not merely counted"
    );
}

/// The alias-leaking invalidation drops everything, whatever the scope.
#[test]
fn test_clear_all_empties_every_registered_cache() {
    let mut caches = Caches::default();
    caches.seed();
    {
        let mut set = caches.set();
        assert_eq!(set.live_entries(), 3, "test setup: every cache is seeded");
        set.clear_all();
        assert_eq!(set.live_entries(), 0, "nothing may survive clear_all");
    }
    assert!(caches.loads.is_empty());
    assert!(caches.addresses.is_empty());
    assert!(caches.dominating.is_empty());
}

/// The failure the counter exists to expose: a cache left out of the
/// registration keeps its entries across an invalidation. Asserting it here
/// states the residual obligation — the `add` list — instead of leaving it
/// to be discovered as a stale value in branchy code.
#[test]
fn test_an_unregistered_cache_survives_every_invalidation() {
    let mut caches = Caches::default();
    caches.seed();

    let mut set = ScopedCacheSet::new();
    // `addresses` deliberately left out.
    set.add(&mut caches.loads).add(&mut caches.dominating);
    assert_eq!(set.registered(), 2);
    assert_eq!(
        set.live_entries(),
        2,
        "live_entries counts only what is registered — the omission is visible here"
    );
    set.clear_all();
    assert_eq!(set.live_entries(), 0);
    drop(set);

    assert_eq!(
        caches.addresses.len(),
        1,
        "an unregistered cache is not flushed: this is why the registration \
         list is the thing a test must pin"
    );
}

/// Degenerate set: nothing registered. Both invalidations are no-ops and
/// the counters read zero rather than panicking on an empty sum.
#[test]
fn test_an_empty_cache_set_invalidates_nothing() {
    let mut set = ScopedCacheSet::new();
    assert_eq!(set.registered(), 0);
    assert_eq!(set.live_entries(), 0);
    set.rotate_for_new_block();
    set.clear_all();
    assert_eq!(set.live_entries(), 0);
}

/// The scope is carried by the wrapper, so it is written where the cache is
/// declared rather than inferred at the flush site.
#[test]
fn test_the_wrappers_report_their_own_scope_and_size() {
    let mut block: BlockScoped<Vec<u32>> = BlockScoped::default();
    let mut function: FnScoped<Option<u32>> = FnScoped::default();

    assert_eq!(block.scope(), CacheScope::Block);
    assert_eq!(function.scope(), CacheScope::Function);
    assert!(block.is_empty() && function.is_empty());

    // Both wrappers are transparent, so the container's own API is what a
    // call site writes — that is what keeps adoption free of churn.
    block.push(7);
    *function = Some(9);
    assert_eq!(ScopedCache::len(&block), 1);
    assert_eq!(ScopedCache::len(&function), 1);

    block.clear();
    function.clear();
    assert!(block.is_empty() && function.is_empty());
}
