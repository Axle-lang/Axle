//! The pass entry: snapshots the call facts the hoisting decisions read, then
//! runs one [`Licm`] rewrite per user function.
//!
//! Entry: the whole program, in the post-check schedule. Exit: every loop's
//! invariant work in a pre-header; the node-id allocator handed back intact.

use std::collections::HashSet;

use axle_hir_core::ids::FunctionId;

use axle_hir::program::HirProgram;

use super::invariance::HoistFacts;
use super::rewrite::Licm;
use super::trap;
use crate::hir_analyses::{may_throw, purity};

/// Hoist loop-invariant scalar `let`s, pure non-throwing calls, and
/// buried invariant sub-expressions out of every function's loops.
///
/// A call whose callee body may abort is a trap like any other: it leaves a loop
/// only where it would have run first anyway.
///
/// `purity` and `may_throw` are phase-3 stamps (`run_analyses`, which runs after
/// this transform), but a call's verdict is needed now, so the pass takes its own
/// snapshot from the same analyses. `run_analyses` recomputes both on the final
/// HIR and supersedes this snapshot for every downstream reader.
pub(in crate::hir_passes) fn run(program: &mut HirProgram) {
    purity::run(program);
    may_throw::compute(program);
    let purity = program.purity.clone();
    let may_throw: HashSet<FunctionId> = program
        .functions
        .iter()
        .filter(|f| f.may_throw())
        .map(|f| f.id)
        .collect();
    let may_trap = trap::functions_that_may_trap(program);
    let mut ids = program.take_node_id_allocator();

    let facts = HoistFacts {
        purity: &purity,
        may_throw: &may_throw,
        may_trap: &may_trap,
    };

    for f in program.iter_user_functions_mut() {
        Licm::rewrite_function(f, facts, &mut ids);
    }
    program.restore_node_id_allocator(ids);
}
