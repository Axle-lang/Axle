//! The pass body: one flow walk per user function, then the proven divisions
//! are folded into the division plan.

use std::collections::HashSet;

use axle_hir::visitor::HirVisit;
use axle_hir::HirProgram;

use super::flow::FlowWalk;
use super::writes;
use crate::hir_analyses::div_facts::{self, GuardHalf};

/// Stamp the non-zero proof on every float `/` and `%` node whose divisor the
/// flow walk proved not `±0.0`: one walk per user function, then the proven
/// divisions are folded into the division plan.
pub(crate) fn run(program: &mut HirProgram) {
    let mut proven = HashSet::new();
    for function in program.iter_user_functions() {
        let aliased = writes::aliased_in(&function.body);
        FlowWalk::new(&aliased, &program.nonneg_values, &mut proven).visit_block(&function.body);
    }
    div_facts::refine(program, &proven, GuardHalf::ProvenPositive);
}
