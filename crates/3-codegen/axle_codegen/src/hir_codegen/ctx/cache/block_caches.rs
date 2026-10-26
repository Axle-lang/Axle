//! Cache-flush registry over
//! [`crate::hir_codegen::ctx::emit_state::EmitState`]'s value caches: the two
//! points where a cached value stops being entailed.
//!
//! - [`BlockCacheRegistry::rotate_for_new_block`] on a basic-block change, where
//!   a per-block entry may name a value recorded in a block that does not
//!   dominate its use.
//! - [`BlockCacheRegistry::clear_for_alias_leaking_call`] on a call that may
//!   write through an alias, or `realloc` a buffer behind one, where even a
//!   dominator-stable pointer is suspect.
//!
//! Forgetting to flush would surface as a silent miscompile in branchy code.
//!
//! Neither entry point enumerates anything. A cache declares its own scope by
//! the wrapper it is stored in — `BlockScoped` or `FnScoped`, from
//! `axle_codegen_kernel::caches` — `BlockCaches::scoped` registers the lot once
//! beside those declarations, and both methods here ask that set, so no
//! invalidation point keeps its own list of caches from memory. The
//! registration is countable: `ScopedCacheSet::live_entries` is what the tests
//! below assert on, so a cache missing from it fails as a number rather than as
//! a name nobody noticed was absent.
//!
//! Ownership of the underlying HashMaps stays on `EmitState`; the registry only
//! takes a `&mut EmitState` borrow.

use crate::hir_codegen::ctx::emit_state::EmitState;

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

    /// Drop every per-block cache entry, leaving the function-scoped ones —
    /// their entries are dominator-stable.
    pub(in crate::hir_codegen) fn rotate_for_new_block(&mut self) {
        self.state.caches.scoped().rotate_for_new_block();
    }

    /// Both scopes — see the module doc for why an alias-leaking call reaches
    /// past the dominator-stable ones.
    pub(in crate::hir_codegen) fn clear_for_alias_leaking_call(&mut self) {
        self.state.caches.scoped().clear_all();
    }
}

#[cfg(test)]
mod tests {
    use axle_common::IntBits;
    use axle_hir::{ArithOp, HirNodeId};

    use axle_codegen_kernel::caches::{LlvmTypeId, LlvmTypeIdentity, SsaIdentity};
    use axle_codegen_kernel::calls::FnParams;
    use axle_codegen_kernel::ir::{Context, Instruction, Int, Pointer, Value};
    use axle_codegen_kernel::module::Module;
    use axle_codegen_kernel::widths::SignFill;

    use crate::hir_codegen::ctx::{
        ArithCacheKey, CastCacheKey, CastOp, GepBounds, GepCacheKey, GepIndex, GepShape,
    };

    use super::*;
    use crate::hir_codegen::ctx::emit_state::HeapPtrSlot;
    use crate::labels;

    /// How many caches [`seed_every_cache`] fills — every one `BlockCaches`
    /// holds. Compared against `ScopedCacheSet::registered`, so the seeding
    /// and the registration cannot drift apart without a failure.
    const SEEDED_CACHE_COUNT: usize = 11;

    /// How many of those survive a block rotation: the function-scoped
    /// heap-pointer cache and the host cache size.
    const FN_SCOPED_CACHE_COUNT: usize = 2;

    /// Real values to seed the caches with. The maps hold addresses, values
    /// and instructions, so a meaningful seed needs a live module — which is
    /// therefore kept alive alongside the values that point into it.
    struct SeedValues<'ctx> {
        _module: Module<'ctx>,
        ptr: Pointer<'ctx>,
        value: Value<'ctx>,
        store: Instruction<'ctx>,
        /// Seeds `llc_bytes`, which holds a bare value rather than a map.
        size: Int<'ctx>,
        /// The GEP key's element type — a real interned type, because the
        /// field's type says it is one.
        elem_ty: LlvmTypeId,
    }

    /// Build a throwaway module with one entry-block `alloca` + `store`
    /// and hand back the three value shapes the caches are keyed on.
    fn seed_values(ctx: &Context) -> SeedValues<'_> {
        let module = ctx.open_module(labels::LL_TEST_MODULE);
        let fn_ty = FnParams::new().fn_type_void(ctx.types());
        let f = module.declare_function(labels::LL_TEST_FN, fn_ty, None);
        let builder = ctx.open_builder();
        let ir = builder.ir();
        ir.position(ir.append_in(f, labels::LL_ENTRY_BB));
        let i32_ty = ctx.types().int(IntBits::B32);
        let ptr = ir
            .alloca_in_entry(i32_ty, labels::LL_TEST_LOCAL)
            .expect("an alloca into a positioned builder");
        let value = i32_ty.const_bits(7, SignFill::Zeroed);
        let store = ir.store(ptr, value).expect("a store into a fresh alloca");
        SeedValues {
            _module: module,
            ptr,
            value: value.into(),
            store,
            size: i32_ty.const_bits(64, SignFill::Zeroed),
            elem_ty: i32_ty.llvm_type_id(),
        }
    }

    /// Put one real entry in **every** cache, so each flush can be observed
    /// emptying exactly what it claims and leaving the rest alone. The count
    /// this produces is what `SEEDED_CACHE_COUNT` pins.
    fn seed_every_cache<'ctx>(state: &mut EmitState<'ctx>, seed: &SeedValues<'ctx>) {
        let id = seed.ptr.ssa_id();
        state.caches.local_load_cache.insert(0, seed.value);
        state
            .caches
            .heap_ptr_cache
            .insert(HeapPtrSlot::Local(0), seed.ptr);
        state.caches.gep_cache.insert(
            GepCacheKey {
                base: id,
                index: GepIndex::Field(0),
                elem_ty: seed.elem_ty,
                shape: GepShape::Flat,
                bounds: GepBounds::Inbounds,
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
                op: CastOp::SignExtend,
                src: id,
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
        // The host cache size is function-scoped like `heap_ptr_cache_fn`; an
        // `Option` rather than a map, and counted like every other cache.
        *state.caches.llc_bytes = Some(seed.size);
    }

    /// Every cache holds an entry before the rotation, and only the
    /// block-scoped ones are empty after.
    ///
    /// The assertion is a **count**, not a walk over a list of field names: a
    /// cache left out of `BlockCaches::scoped` keeps its seeded entry, so
    /// `live_entries` stays above the function-scoped floor and this fails.
    #[test]
    fn test_rotate_for_new_block_empties_every_block_scoped_cache() {
        let ctx = Context::new();
        let seed = seed_values(&ctx);
        let mut state: EmitState<'_> = EmitState::default();
        seed_every_cache(&mut state, &seed);

        let seeded = state.caches.scoped().live_entries();
        assert_eq!(
            seeded, SEEDED_CACHE_COUNT,
            "test setup: every cache must hold exactly one entry, and every \
             cache must be registered — {seeded} of {SEEDED_CACHE_COUNT} were \
             counted, so one is seeded and unregistered or not seeded at all"
        );

        BlockCacheRegistry::new(&mut state).rotate_for_new_block();
        assert_eq!(
            state.caches.scoped().live_entries(),
            FN_SCOPED_CACHE_COUNT,
            "rotate_for_new_block must empty the block-scoped caches and leave \
             the function-scoped ones — their entries are dominator-stable"
        );
        assert!(
            !state.caches.heap_ptr_cache_fn.is_empty(),
            "the function-scoped heap-pointer cache is the one that must survive"
        );
    }

    /// The alias-leaking flush takes both scopes: after it nothing is held.
    #[test]
    fn test_clear_for_alias_leaking_call_empties_every_cache() {
        let ctx = Context::new();
        let seed = seed_values(&ctx);
        let mut state: EmitState<'_> = EmitState::default();
        seed_every_cache(&mut state, &seed);

        BlockCacheRegistry::new(&mut state).clear_for_alias_leaking_call();
        assert_eq!(
            state.caches.scoped().live_entries(),
            0,
            "a callee may write through an aliased pointer, so no cache — of \
             either scope — may survive the call"
        );
    }

    /// The registration is complete, asked as a number rather than as a list.
    ///
    /// `registered` counts what `scoped` handed the set; `SEEDED_CACHE_COUNT`
    /// is what the seeding above fills. A cache added to `BlockCaches` and
    /// wired into neither is invisible to both, which is the one hole no test
    /// on this side can close — but a cache wired into one and not the other
    /// fails here, and that is the mistake an edit actually makes.
    #[test]
    fn test_every_seeded_cache_is_registered_with_a_scope() {
        let mut state: EmitState<'_> = EmitState::default();
        assert_eq!(
            state.caches.scoped().registered(),
            SEEDED_CACHE_COUNT,
            "every cache the seeding fills must be registered with a scope"
        );
    }
}
