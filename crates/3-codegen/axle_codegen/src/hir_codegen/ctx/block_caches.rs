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
//! place, and the tests below seed every cache with a real LLVM value
//! before each flush, so a cache that never gets listed in its matching
//! enumeration is still populated afterwards and fails by name.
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
    /// or stays out (if it's function-scoped). The test
    /// `test_rotate_for_new_block_empties_every_per_block_cache` below
    /// pins the invariant: it seeds every per-block cache with a real
    /// value first, so a cache missing from this list is still
    /// populated after the call and the assertion names it.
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
    /// call. The test
    /// `test_clear_all_fn_scope_caches_empties_every_fn_scope_cache`
    /// below pins the invariant on a seeded cache, and additionally
    /// pins that the per-block enumeration is *not* run here.
    pub(in crate::hir_codegen) fn clear_all_fn_scope_caches(&mut self) {
        self.state.caches.heap_ptr_cache_fn.clear();
        // Listed for the enumeration's sake rather than for a stale answer:
        // the figure is a process-wide constant no callee can change, and the
        // cross-function reset is `reset_per_function_state`. Dropping it here
        // costs a second entry-block call in a function that prefetches after
        // an alias-leaking one, which is outside every loop either way.
        self.state.caches.llc_bytes = None;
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
    use super::super::cache_keys::{ArithCacheKey, CastCacheKey, GepCacheKey};
    use super::super::emit_state::HeapPtrSlot;
    use super::*;
    use crate::labels;
    use axle_hir::{ArithOp, HirNodeId};
    use inkwell::context::Context;
    use inkwell::module::Module;
    use inkwell::values::{AsValueRef, BasicValueEnum, InstructionValue, PointerValue};

    /// Number of per-block caches [`BlockCacheRegistry::rotate_for_new_block`]
    /// flushes — the length of [`per_block_emptiness`]'s enumeration. A new
    /// per-block cache raises both together.
    const PER_BLOCK_CACHE_COUNT: usize = 9;

    /// Real LLVM values to seed the caches with. The maps hold
    /// `PointerValue` / `BasicValueEnum` / `InstructionValue`, so a
    /// meaningful seed needs an inkwell context — and the `store`
    /// instruction is owned by the module, which is therefore kept alive
    /// alongside the values that point into it.
    struct SeedValues<'ctx> {
        _module: Module<'ctx>,
        ptr: PointerValue<'ctx>,
        value: BasicValueEnum<'ctx>,
        store: InstructionValue<'ctx>,
    }

    /// Build a throwaway module with one entry-block `alloca` + `store`
    /// and hand back the three value shapes the caches are keyed on.
    fn seed_values(ctx: &Context) -> SeedValues<'_> {
        let module = ctx.create_module(labels::LL_TEST_MODULE);
        let fn_ty = ctx.void_type().fn_type(&[], false);
        let f = module.add_function(labels::LL_TEST_FN, fn_ty, None);
        let entry = ctx.append_basic_block(f, labels::LL_ENTRY_BB);
        let builder = ctx.create_builder();
        builder.position_at_end(entry);
        let i32_ty = ctx.i32_type();
        let ptr = builder
            .build_alloca(i32_ty, labels::LL_TEST_LOCAL)
            .expect("an alloca into a positioned builder");
        let value = i32_ty.const_int(7, false);
        let store = builder
            .build_store(ptr, value)
            .expect("a store into a fresh alloca");
        SeedValues {
            _module: module,
            ptr,
            value: value.into(),
            store,
        }
    }

    /// Put one real entry in **every** cache — the per-block ones and the
    /// function-scoped one — so each flush can be observed emptying
    /// exactly the maps it claims and leaving the others alone.
    fn seed_every_cache<'ctx>(state: &mut EmitState<'ctx>, seed: &SeedValues<'ctx>) {
        let id = seed.ptr.as_value_ref() as u64;
        state.caches.local_load_cache.insert(0, seed.value);
        state
            .caches
            .heap_ptr_cache
            .insert(HeapPtrSlot::Local(0), seed.ptr);
        state.caches.gep_cache.insert(
            GepCacheKey {
                base: id,
                index: 0,
                elem_ty: 0,
                two_index: false,
                struct_field: false,
                hint: false,
            },
            seed.ptr,
        );
        state.caches.gep_value_cache.insert(id, seed.value);
        state.caches.field_load_cache.insert(id, seed.value);
        state
            .caches
            .arith_cache
            .insert(ArithCacheKey::for_op(ArithOp::Add, id, id), seed.value);
        state.caches.cast_cache.insert(
            CastCacheKey {
                op_tag: CastCacheKey::SEXT,
                src_id: id,
                dst_width: 64,
            },
            seed.value,
        );
        state.caches.pending_local_stores.insert(0, seed.store);
        state
            .caches
            .array_arg_spill_cache
            .insert(HirNodeId::new(0), seed.ptr);
        state
            .caches
            .heap_ptr_cache_fn
            .insert(HeapPtrSlot::Param(0), seed.ptr);
    }

    /// The per-block caches as `(field name, is_empty)`. Enumerated once
    /// so the seeded-before and flushed-after assertions walk the same
    /// list and a failure names the cache that misbehaved.
    fn per_block_emptiness(state: &EmitState<'_>) -> [(&'static str, bool); PER_BLOCK_CACHE_COUNT] {
        [
            ("local_load_cache", state.caches.local_load_cache.is_empty()),
            ("heap_ptr_cache", state.caches.heap_ptr_cache.is_empty()),
            ("gep_cache", state.caches.gep_cache.is_empty()),
            ("gep_value_cache", state.caches.gep_value_cache.is_empty()),
            ("field_load_cache", state.caches.field_load_cache.is_empty()),
            ("arith_cache", state.caches.arith_cache.is_empty()),
            ("cast_cache", state.caches.cast_cache.is_empty()),
            (
                "pending_local_stores",
                state.caches.pending_local_stores.is_empty(),
            ),
            (
                "array_arg_spill_cache",
                state.caches.array_arg_spill_cache.is_empty(),
            ),
        ]
    }

    /// Every per-block cache holds an entry before the rotation and none
    /// holds one after. Dropping a single `.clear()` from
    /// `rotate_for_new_block` leaves that one map populated, and the
    /// post-rotation loop fails naming it — the seeded-before loop is what
    /// makes that true, since an unseeded map is vacuously empty.
    #[test]
    fn test_rotate_for_new_block_empties_every_per_block_cache() {
        let ctx = Context::create();
        let seed = seed_values(&ctx);
        let mut state: EmitState<'_> = EmitState::default();
        seed_every_cache(&mut state, &seed);

        for (name, empty) in per_block_emptiness(&state) {
            assert!(
                !empty,
                "test setup: {name} must hold an entry before rotate"
            );
        }
        BlockCacheRegistry::new(&mut state).rotate_for_new_block();
        for (name, empty) in per_block_emptiness(&state) {
            assert!(empty, "rotate_for_new_block left {name} populated");
        }
        assert!(
            !state.caches.heap_ptr_cache_fn.is_empty(),
            "rotate_for_new_block must leave the function-scoped \
             heap_ptr_cache_fn intact — its entries are dominator-stable"
        );
    }

    /// Sibling guard for the function-scoped flush: every fn-scoped cache
    /// is emptied, and the per-block caches — a separate enumeration — are
    /// left untouched, so an alias-leaking call cannot silently acquire
    /// the block rotation as a side effect.
    #[test]
    fn test_clear_all_fn_scope_caches_empties_every_fn_scope_cache() {
        let ctx = Context::create();
        let seed = seed_values(&ctx);
        let mut state: EmitState<'_> = EmitState::default();
        seed_every_cache(&mut state, &seed);

        assert!(
            !state.caches.heap_ptr_cache_fn.is_empty(),
            "test setup: heap_ptr_cache_fn must hold an entry before the flush"
        );
        BlockCacheRegistry::new(&mut state).clear_all_fn_scope_caches();
        assert!(
            state.caches.heap_ptr_cache_fn.is_empty(),
            "clear_all_fn_scope_caches left heap_ptr_cache_fn populated"
        );
        for (name, empty) in per_block_emptiness(&state) {
            assert!(
                !empty,
                "clear_all_fn_scope_caches must not flush the per-block {name}"
            );
        }
    }

    /// The combined entry point runs both enumerations: after an
    /// alias-leaking call nothing survives in any cache.
    #[test]
    fn test_clear_for_alias_leaking_call_empties_every_cache() {
        let ctx = Context::create();
        let seed = seed_values(&ctx);
        let mut state: EmitState<'_> = EmitState::default();
        seed_every_cache(&mut state, &seed);

        BlockCacheRegistry::new(&mut state).clear_for_alias_leaking_call();
        for (name, empty) in per_block_emptiness(&state) {
            assert!(empty, "clear_for_alias_leaking_call left {name} populated");
        }
        assert!(
            state.caches.heap_ptr_cache_fn.is_empty(),
            "clear_for_alias_leaking_call left heap_ptr_cache_fn populated"
        );
    }
}
