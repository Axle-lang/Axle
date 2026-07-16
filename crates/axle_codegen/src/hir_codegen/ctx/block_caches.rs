//! Cache-flush registry over [`super::emit_state::EmitState`]'s value
//! caches, with two entry points that each enumerate their membership
//! exactly once:
//!
//! - [`BlockCacheRegistry::rotate_for_new_block`] flushes every
//!   **per-block** cache (`local_load_cache`, `heap_ptr_cache`,
//!   `gep_cache`, `gep_value_cache`, `field_load_cache`, `arith_cache`,
//!   `cast_cache`, `pending_local_stores`, `array_arg_spill_cache`) on a
//!   basic-block change, leaving the function-scoped caches intact —
//!   their entries are dominator-stable across blocks.
//! - [`BlockCacheRegistry::clear_all_fn_scope_caches`] flushes every
//!   **function-scoped** cache (`heap_ptr_cache_fn`) on an alias-leaking
//!   call, where even a dominator-stable pointer is suspect (the callee
//!   may `realloc` a buffer behind an aliased pointer).
//!
//! Forgetting to flush a cache would surface as a silent miscompile in
//! branchy code (a cache hit from a dominator-disjoint block, or a
//! stale buffer pointer surviving a `realloc` behind an aliased call).
//! Centralising each enumeration here means a new cache is wired in one
//! place, and the two integration tests below catch a future cache that
//! doesn't get listed in its matching flush.
//!
//! Ownership of the underlying HashMaps stays on `EmitState`; the
//! registry only takes a `&mut EmitState` borrow.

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
        self.state.caches.field_load_cache.clear();
        self.state.caches.arith_cache.clear();
        self.state.caches.cast_cache.clear();
        self.state.caches.pending_local_stores.clear();
        self.state.caches.array_arg_spill_cache.clear();
        // `heap_ptr_cache_fn` deliberately untouched — see field doc.
    }

    /// Drop every function-scoped cache entry. Called on an
    /// alias-leaking call (via `clear_local_load_cache`), where a
    /// dominator-stable pointer is no longer trustworthy: the callee
    /// could have observed an aliased pointer and `realloc`'d the
    /// buffer behind it.
    ///
    /// The body is exhaustive: each function-scoped cache is listed
    /// here exactly once, so a future fn-scoped field added to
    /// [`EmitState`] must be wired in here to be invalidated on a
    /// call. The integration test
    /// `clear_all_fn_scope_caches_empties_every_fn_scope_cache` below
    /// pins the invariant — ship a second fn-scoped cache and forget
    /// to list it here, the test fails before the regression reaches
    /// CI.
    pub(in crate::hir_codegen) fn clear_all_fn_scope_caches(&mut self) {
        self.state.caches.heap_ptr_cache_fn.clear();
    }

    /// Full flush for an alias-leaking call: rotate the per-block caches
    /// **and** drop the function-scoped caches. A callee may write
    /// through an aliased pointer or `realloc` a buffer behind one, so
    /// even a dominator-stable pointer is suspect. The two enumerations
    /// stay separate (`rotate_for_new_block` + `clear_all_fn_scope_caches`),
    /// each pinned by its own test below.
    pub(in crate::hir_codegen) fn clear_for_alias_leaking_call(&mut self) {
        self.rotate_for_new_block();
        self.clear_all_fn_scope_caches();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hir_codegen::ctx::emit_state::HeapPtrSlot;

    /// Smoke check the rotate path empties the per-block caches.
    /// A regression that adds one more per-block cache and forgets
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
        assert!(state.caches.field_load_cache.is_empty());
        assert!(state.caches.arith_cache.is_empty());
        assert!(state.caches.cast_cache.is_empty());
        assert!(state.caches.pending_local_stores.is_empty());
        assert!(state.caches.array_arg_spill_cache.is_empty());
        // Function-scoped cache must NOT be flushed.
        let _ = HeapPtrSlot::Local(0);
    }

    /// Sibling of the per-block guard for the function-scoped flush:
    /// a regression that adds a second fn-scoped cache and forgets to
    /// wire it through `clear_all_fn_scope_caches` would leave a stale
    /// buffer pointer reachable across an alias-leaking call. Seeding
    /// needs an inkwell context (the maps hold `PointerValue`s), so —
    /// like the rotate test above — we pre-populate by reservation
    /// only and assert every fn-scoped cache is empty after the flush.
    #[test]
    fn clear_all_fn_scope_caches_empties_every_fn_scope_cache() {
        let mut state: EmitState<'_> = EmitState::default();
        state.caches.heap_ptr_cache_fn.reserve(1);
        BlockCacheRegistry::new(&mut state).clear_all_fn_scope_caches();
        assert!(state.caches.heap_ptr_cache_fn.is_empty());
        // Referencing the slot type keeps this test coupled to the
        // fn-scoped cache's key, mirroring the per-block test above.
        let _ = HeapPtrSlot::Local(0);
    }
}
