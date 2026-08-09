//! Fixture: the third formatted shape — the receiver ends the line.
//!
//! rustfmt keeps `cg.hir` together and breaks before the method, so `.hir`
//! is neither followed by a dot on its line nor alone at the head of one.
//! Both the single-line pattern and the leading-dot pattern miss it. This
//! shape hid a real `catch_closure` read from two hand-written greps.

use crate::hir_codegen::ProgramCodegen;

pub(in crate::hir_codegen) fn accepted_ids(cg: &ProgramCodegen, expected: TypeId) -> Vec<u32> {
    cg.hir
        .catch_closure(expected)
        .iter()
        .map(|t| t.0)
        .collect()
}
