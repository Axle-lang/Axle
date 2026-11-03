//! Cache API for `expr::args::array_arg_pointer`'s non-lvalue spill —
//! split out of [`super::cache_api`] to keep that file under the
//! per-file line cap (CONV-017). Same block-scoped invalidation regime
//! as the rest of the cache family (`rotate_caches_for_current_block`,
//! see [`super::block_caches::BlockCacheRegistry`]).
//!
//! Both accessors go through [`super::cache_api`]'s `cached_in` / `record_in`,
//! like the value and address halves: the rotation is the door's, so this file
//! cannot be the one that forgets it.

use axle_codegen_kernel::ir::Pointer;

use crate::hir_codegen::ctx::ProgramCodegen;

impl<'ctx, 'hir> ProgramCodegen<'ctx, 'hir> {
    /// Look up the entry alloca already spilled for a computed
    /// (non-`Local`/`Param`) static-array argument at `node` — see
    /// [`crate::hir_codegen::ctx::cache::block_cache_state::BlockCaches::array_arg_spill_cache`].
    /// Returns `None` on first sight or after a block change.
    pub(in crate::hir_codegen) fn cached_array_arg_spill(
        &mut self,
        node: axle_hir::HirNodeId,
    ) -> Option<Pointer<'ctx>> {
        self.cached_in(&node, |c| &c.array_arg_spill_cache)
    }

    /// Record a freshly-spilled entry alloca for `node` so a later
    /// occurrence of the exact same argument expression in the same
    /// block reuses it instead of allocating + storing again.
    pub(in crate::hir_codegen) fn record_array_arg_spill(
        &mut self,
        node: axle_hir::HirNodeId,
        ptr: Pointer<'ctx>,
    ) {
        self.record_in(node, ptr, |c| &mut c.array_arg_spill_cache);
    }
}

#[cfg(test)]
mod tests {
    use axle_common::IntBits;
    use axle_hir::stdlib_metadata::StdlibMetadata;
    use axle_hir::{HirNodeId, HirProgram};

    use axle_codegen_kernel::calls::FnParams;
    use axle_codegen_kernel::ir::Context;

    use crate::hir_codegen::{CodegenOptions, ProgramCodegen};

    /// Build a bare `ProgramCodegen` with the builder positioned in a
    /// fresh `void()` function entry block — mirrors
    /// `optimization::intrinsics::assume`'s own `cg_with_entry` fixture.
    fn cg_with_entry<'ctx, 'hir>(
        context: &'ctx Context,
        hir: &'hir HirProgram,
    ) -> ProgramCodegen<'ctx, 'hir> {
        let cg = ProgramCodegen::new_with_opts(
            context,
            "array_arg_spill_test",
            StdlibMetadata::empty(),
            hir,
            CodegenOptions::default(),
        )
        .expect("ProgramCodegen::new_with_opts must succeed");
        let f = cg.mcg.module.declare_function(
            "probe",
            FnParams::new().fn_type_void(context.types()),
            None,
        );
        let entry = cg.ir().append_in(f, "entry");
        cg.ir().position(entry);
        cg
    }

    /// A miss on first sight, then a hit for the same node in the same
    /// block, then a miss for a different node — the three states
    /// `array_arg_pointer` depends on to decide whether to re-spill.
    #[test]
    fn test_array_arg_spill_cache_hits_only_the_same_node_in_block() {
        let context = Context::new();
        let hir = HirProgram::default();
        let mut cg = cg_with_entry(&context, &hir);
        let node = HirNodeId::new(7);
        let other = HirNodeId::new(8);

        assert!(
            cg.cached_array_arg_spill(node).is_none(),
            "nothing spilled yet"
        );

        let i64_ty = context.types().int(IntBits::B64);
        let alloca = cg.ir().alloca_in_entry(i64_ty, "spill").expect("alloca");
        cg.record_array_arg_spill(node, alloca);

        assert_eq!(
            cg.cached_array_arg_spill(node),
            Some(alloca),
            "the same node hits the cache"
        );
        assert!(
            cg.cached_array_arg_spill(other).is_none(),
            "a different node is still a miss"
        );
    }

    /// A block change invalidates the spill cache, same as every other
    /// per-block cache in the family — a stale pointer must not survive
    /// into a dominator-disjoint block.
    #[test]
    fn test_array_arg_spill_cache_cleared_on_block_change() {
        let context = Context::new();
        let hir = HirProgram::default();
        let mut cg = cg_with_entry(&context, &hir);
        let node = HirNodeId::new(3);

        let i64_ty = context.types().int(IntBits::B64);
        let alloca = cg.ir().alloca_in_entry(i64_ty, "spill").expect("alloca");
        cg.record_array_arg_spill(node, alloca);
        assert_eq!(cg.cached_array_arg_spill(node), Some(alloca));

        let f = cg.ir().insert_block().and_then(|bb| bb.parent());
        let next = cg
            .ir()
            .append_in(f.expect("probe function must exist"), "next");
        cg.ir().position(next);

        assert!(
            cg.cached_array_arg_spill(node).is_none(),
            "a new block must not see the prior block's spill"
        );
    }

    /// The bulk-write door (`memset` / `memcpy` idioms) changes the buffer's
    /// contents without changing its identity, so the value caches go — the
    /// spill included. A later occurrence of the same node would otherwise
    /// re-read the pre-write array.
    #[test]
    fn test_array_arg_spill_cache_cleared_by_a_bulk_buffer_write() {
        let context = Context::new();
        let hir = HirProgram::default();
        let mut cg = cg_with_entry(&context, &hir);
        let node = HirNodeId::new(11);

        let i64_ty = context.types().int(IntBits::B64);
        let alloca = cg.ir().alloca_in_entry(i64_ty, "spill").expect("alloca");
        cg.record_array_arg_spill(node, alloca);
        assert_eq!(cg.cached_array_arg_spill(node), Some(alloca));

        cg.invalidate_loads_through_buffer();
        assert!(
            cg.cached_array_arg_spill(node).is_none(),
            "a bulk write invalidates the value the spill holds"
        );
    }
}
