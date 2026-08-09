//! Fixture: a lowerer that opens the HIR inline, on one line.
//!
//! The shape a naive `cg.hir.` grep does catch. Kept in the suite so that
//! widening the pattern for the split forms never loses the original.

use crate::hir_codegen::ProgramCodegen;

pub(in crate::hir_codegen) fn emit_prologue(cg: &mut ProgramCodegen) {
    if cg.hir.uses_simd {
        emit_simd_init(cg);
    }
}
