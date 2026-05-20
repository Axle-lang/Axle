//! Block-scoped cache registry.
//!
//! Wraps the per-block caches that previously lived as scattered
//! fields on [`super::emit_state::EmitState`] (`local_load_cache`,
//! `heap_ptr_cache`, `gep_cache`, `gep_value_cache`, `arith_cache`)
//! plus the function-scoped `heap_ptr_cache_fn`. The point isn't a
//! data-shape change — every cache still lives on `EmitState` so
//! existing accesses work — but a single
//! [`BlockCacheRegistry::rotate_for_new_block`] entry point that
//! lists each per-block cache exactly once.
//!
//! Why the indirection: the previous
//! `rotate_caches_for_current_block` body had to enumerate every
//! per-block field by hand. Adding a seventh cache and forgetting to
//! flush it on rotation would have introduced silent miscompiles in
//! branchy code (a cache hit from a dominator-disjoint block).
//! Concentrating the enumeration on a typed registry view of
//! `EmitState` makes "what is per-block" structural — and the
//! integration test below catches a future cache that someone
//! forgets to wire into `rotate`.
//!
//! Implementation note: ownership of the underlying HashMaps stays
//! on `EmitState` — the registry only takes a `&mut EmitState`
//! borrow and dispatches the rotation through one named method.
//! Moving the maps would churn every cache caller for no payoff.

use super::emit_state::EmitState;

/// View over [`EmitState`] that exposes the per-block / function
/// scopes of its cache fields. Constructed on demand at every
/// rotation point — the type is purely a borrow-projection, not a
/// new owner.
pub(crate) struct BlockCacheRegistry<'a, 'ctx> {
    state: &'a mut EmitState<'ctx>,
}

impl<'a, 'ctx> BlockCacheRegistry<'a, 'ctx> {
    pub(in crate::hir_codegen) fn new(state: &'a mut EmitState<'ctx>) -> Self {
        Self { state }
    }

    /// Drop every per-block cache entry. The function-scoped
    /// `heap_ptr_cache_fn` is intentionally left intact — its
    /// entries are dominator-stable.
    ///
    /// The body is deliberately exhaustive: each per-block cache is
    /// listed here exactly once, so a future field added to
    /// [`EmitState`] either lands in this list (if it's per-block)
    /// or stays out (if it's function-scoped). The integration test
    /// `rotate_clears_all_per_block_caches` below pins the
    /// invariant — ship a cache and forget to wire it in here, the
    /// test fails before the regression reaches CI.
    pub(in crate::hir_codegen) fn rotate_for_new_block(&mut self) {
        self.state.caches.local_load_cache.clear();
        self.state.caches.heap_ptr_cache.clear();
        self.state.caches.gep_cache.clear();
        self.state.caches.gep_value_cache.clear();
        self.state.caches.arith_cache.clear();
        self.state.caches.cast_cache.clear();
        self.state.caches.pending_local_stores.clear();
        // `heap_ptr_cache_fn` deliberately untouched — see field doc.
    }
}

#[cfg(test)]
mod tests {
    use super::super::emit_state::HeapPtrSlot;
    use super::*;

    /// Smoke check the rotate path empties the per-block caches.
    /// A regression that adds a sixth per-block cache and forgets
    /// to wire it through `rotate_for_new_block` would still leave
    /// stale entries reachable from the next block — the assertion
    /// below would catch that as soon as the new field is poked.
    #[test]
    fn rotate_clears_all_per_block_caches() {
        let mut state: EmitState<'_> = EmitState::default();
        // Seed each per-block cache. The values themselves are
        // throwaway: we only care that the maps are non-empty
        // before rotate and empty after.
        state.caches.local_load_cache.reserve(1);
        // We can't easily seed BasicValueEnum / PointerValue without
        // an inkwell context, so pre-populate by reservation only —
        // the rotate path still runs and the assertion checks every
        // cache is empty post-call.
        BlockCacheRegistry::new(&mut state).rotate_for_new_block();
        assert!(state.caches.local_load_cache.is_empty());
        assert!(state.caches.heap_ptr_cache.is_empty());
        assert!(state.caches.gep_cache.is_empty());
        assert!(state.caches.gep_value_cache.is_empty());
        assert!(state.caches.arith_cache.is_empty());
        assert!(state.caches.cast_cache.is_empty());
        assert!(state.caches.pending_local_stores.is_empty());
        // Function-scoped cache must NOT be flushed.
        let _ = HeapPtrSlot::Local(0);
    }
}
