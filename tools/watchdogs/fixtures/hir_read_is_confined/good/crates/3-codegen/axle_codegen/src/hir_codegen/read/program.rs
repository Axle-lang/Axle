//! Fixture: the reading surface itself.
//!
//! This folder is where opening `cg.hir` is the point, in every formatted
//! shape. A gate that rejected these would have no home to send violations
//! to.

use crate::hir_codegen::ProgramCodegen;

/// Inline shape.
pub(in crate::hir_codegen) fn needs_simd_init(cg: &ProgramCodegen<'_, '_>) -> bool {
    cg.hir.uses_simd
}

/// Leading-dot continuation shape.
pub(in crate::hir_codegen) fn definition<'hir>(
    cg: &ProgramCodegen<'_, 'hir>,
    id: FunctionId,
) -> Option<&'hir HirFunction> {
    cg
        .hir
        .try_function(id)
}

/// Receiver-ends-the-line shape.
pub(in crate::hir_codegen) fn catch_accepts(cg: &ProgramCodegen<'_, '_>, id: TypeId) -> Vec<TypeId> {
    cg.hir
        .catch_closure(id)
}
