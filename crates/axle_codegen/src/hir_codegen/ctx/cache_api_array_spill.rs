//! Cache API for `expr::args::array_arg_pointer`'s non-lvalue spill —
//! split out of [`super::cache_api`] to keep that file under the
//! per-file line cap (CONV-017). Same block-scoped invalidation regime
//! as the rest of the cache family (`rotate_caches_for_current_block`,
//! see [`super::block_caches::BlockCacheRegistry`]).

use super::ProgramCodegen;
use inkwell::values::PointerValue;

impl<'ctx, 'hir> ProgramCodegen<'ctx, 'hir> {
    /// Look up the entry alloca already spilled for a computed
    /// (non-`Local`/`Param`) static-array argument at `node` — see
    /// [`super::emit_state::BlockCaches::array_arg_spill_cache`].
    /// Returns `None` on first sight or after a block change.
    pub(in crate::hir_codegen) fn cached_array_arg_spill(
        &mut self,
        node: axle_hir::HirNodeId,
    ) -> Option<PointerValue<'ctx>> {
        if self.rotate_caches_for_current_block() {
            return None;
        }
        self.state.caches.array_arg_spill_cache.get(&node).copied()
    }

    /// Record a freshly-spilled entry alloca for `node` so a later
    /// occurrence of the exact same argument expression in the same
    /// block reuses it instead of allocating + storing again.
    pub(in crate::hir_codegen) fn record_array_arg_spill(
        &mut self,
        node: axle_hir::HirNodeId,
        ptr: PointerValue<'ctx>,
    ) {
        self.rotate_caches_for_current_block();
        self.state.caches.array_arg_spill_cache.insert(node, ptr);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hir_codegen::{CodegenOptions, ProgramCodegen};
    use axle_hir::stdlib_metadata::StdlibMetadata;
    use axle_hir::{HirNodeId, HirProgram};
    use inkwell::context::Context;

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
        let void_ty = context.void_type();
        let f = cg
            .mcg
            .module
            .add_function("probe", void_ty.fn_type(&[], false), None);
        let entry = context.append_basic_block(f, "entry");
        cg.ir().position(entry);
        cg
    }

    /// A miss on first sight, then a hit for the same node in the same
    /// block, then a miss for a different node — the three states
    /// `array_arg_pointer` depends on to decide whether to re-spill.
    #[test]
    fn test_array_arg_spill_cache_hits_only_the_same_node_in_block() {
        let context = Context::create();
        let hir = HirProgram::default();
        let mut cg = cg_with_entry(&context, &hir);
        let node = HirNodeId::new(7);
        let other = HirNodeId::new(8);

        assert!(
            cg.cached_array_arg_spill(node).is_none(),
            "nothing spilled yet"
        );

        let i64_ty = context.i64_type();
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
        let context = Context::create();
        let hir = HirProgram::default();
        let mut cg = cg_with_entry(&context, &hir);
        let node = HirNodeId::new(3);

        let i64_ty = context.i64_type();
        let alloca = cg.ir().alloca_in_entry(i64_ty, "spill").expect("alloca");
        cg.record_array_arg_spill(node, alloca);
        assert_eq!(cg.cached_array_arg_spill(node), Some(alloca));

        let f = cg.ir().insert_block().and_then(|bb| bb.get_parent());
        let next = context.append_basic_block(
            f.expect("probe function must exist"),
            "next",
        );
        cg.ir().position(next);

        assert!(
            cg.cached_array_arg_spill(node).is_none(),
            "a new block must not see the prior block's spill"
        );
    }
}
