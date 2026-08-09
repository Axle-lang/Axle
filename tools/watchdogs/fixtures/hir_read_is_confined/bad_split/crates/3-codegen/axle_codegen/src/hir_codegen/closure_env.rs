//! Fixture: the rustfmt-split access — the blind spot.
//!
//! Identical in meaning to `cg.hir.try_function(fid)`, but rustfmt breaks the
//! chain over three lines and `.hir` lands alone on a continuation line. A
//! gate matching only `cg.hir.` reports OK over this file. Nine accesses of
//! exactly this shape were live in codegen while a single-line grep counted
//! four.

use crate::hir_codegen::ProgramCodegen;

pub(in crate::hir_codegen) fn env_layout(cg: &ProgramCodegen, fid: FunctionId) -> Option<&Layout> {
    let f = cg
        .hir
        .try_function(fid)
        .expect("the current function id is in range");
    f.closure_env.as_ref()
}
