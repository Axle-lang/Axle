//! Fixture: the allowlisted addressing layer.
//!
//! `current_fn` / `type_def` answer *which node*; the `read/` functions built
//! on them answer *what it says*. A bounds-checked table lookup decides
//! nothing, so it is not a place a sema fact can be re-derived — which is why
//! this one file is exempt rather than the whole `ctx/` folder.

use super::ProgramCodegen;

impl<'ctx, 'hir> ProgramCodegen<'ctx, 'hir> {
    pub(in crate::hir_codegen) fn current_fn(&self) -> Option<&'hir axle_hir::HirFunction> {
        let fid = self.state.bindings.current_fn_id?;
        self.hir.functions.get(fid.0 as usize)
    }

    pub(in crate::hir_codegen) fn type_def(
        &self,
        id: axle_hir::TypeId,
    ) -> Option<&'hir axle_hir::HirTypeDef> {
        self.hir.types.get(id.0 as usize).map(|(_, d)| d)
    }
}
