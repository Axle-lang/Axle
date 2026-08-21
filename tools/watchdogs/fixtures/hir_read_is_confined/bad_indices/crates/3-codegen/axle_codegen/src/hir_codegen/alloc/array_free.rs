//! Fixture: a lowerer that opens the derived member registry.
//!
//! `TypeIndices` is computed from the same `HirProgram` the gate confines, so
//! a lowerer reading it directly re-derives a fact `read/class.rs` answers —
//! and this is the shape that was live: rustfmt breaks the chain after
//! `cg.indices`, which a single-line `cg.indices.destructors` grep never sees.

use crate::hir_codegen::ProgramCodegen;

pub(in crate::hir_codegen) fn emit_dtor_then_free(cg: &mut ProgramCodegen, class: TypeId) {
    let &dtor_fid = cg
        .indices
        .destructors
        .get(&class)
        .expect("the class registers a destructor");
    call(cg, dtor_fid);
}
