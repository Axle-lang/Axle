//! Fixture: the derived registry's home on the reading surface.
//!
//! One function per question, so the answer a release site gets is the answer
//! the allocation site got. Reading `cg.indices` here is the point.

use crate::hir_codegen::ProgramCodegen;

/// The destructor of `id`, or `None` when its teardown runs none.
pub(in crate::hir_codegen) fn destructor(
    cg: &ProgramCodegen<'_, '_>,
    id: TypeId,
) -> Option<FunctionId> {
    cg.indices.destructors.get(&id).copied()
}

/// The class `id` derives from — rustfmt-split shape, accepted here too.
pub(in crate::hir_codegen) fn base(cg: &ProgramCodegen<'_, '_>, id: TypeId) -> Option<TypeId> {
    cg
        .indices
        .class_bases
        .get(&id)
        .copied()
        .flatten()
}
