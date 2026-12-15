//! The pass over the program: each function that may host a moved loop, its
//! admitted moves in body order, each applied in turn.

use std::collections::HashSet;

use axle_hir_core::ids::FunctionId;
use axle_hir_core::verdict::HirFunctionKind;

use axle_hir::program::{HirFunction, HirProgram, NodeIdAllocator};

use super::journal;
use super::plan::LoopMove;
use crate::hir_passes::loops::simd_multiversion::gaining::GainingLoops;

/// Move every qualifying hot loop of the program into a function of its own.
/// `entered` are the functions a switch enters, which a loop calling one makes
/// hot; it is empty on the first round, before any is chosen.
///
/// `already_outlined` are the functions an earlier round made out of a loop,
/// each little more than that loop: asking one for its own loops would nest a
/// call inside the call just made. The ids of the functions this round makes
/// join the set.
pub(in crate::hir_passes::loops::simd_multiversion) fn outline_hot_loops(
    program: &mut HirProgram,
    gaining: &mut GainingLoops,
    entered: &HashSet<FunctionId>,
    already_outlined: &mut HashSet<FunctionId>,
    ids: &mut NodeIdAllocator,
) {
    let existing = program.functions.len();
    // Read at the first caller that moves a loop, and extended with each
    // function made, so a round reads the table's names once.
    let mut taken_names: Option<HashSet<String>> = None;

    for index in 0..existing {
        let Some(f) = program
            .functions
            .get(index)
            .filter(|f| LoopMove::may_leave(f) && !already_outlined.contains(&f.id))
        else {
            continue;
        };
        let moves = LoopMove::all_of(program, f, gaining, entered);
        if moves.is_empty() {
            continue;
        }
        let id = f.id;
        let taken = taken_names.get_or_insert_with(|| LoopMove::function_names(program));
        let first_ordinal = LoopMove::first_free_ordinal(taken, &f.name);

        let made: Vec<FunctionId> = moves
            .into_iter()
            .enumerate()
            .filter_map(|(offset, planned)| {
                let ordinal = first_ordinal + offset;
                let (anchor, because) = (planned.anchor, planned.because);
                let moved_into = planned.apply(program, index, ordinal, ids);
                journal::file_applied(program, index, anchor, because, moved_into);
                moved_into
            })
            .collect();
        let moved = made.len();
        let made_names = made
            .iter()
            .map(|&made_id| program.function(made_id).name.clone());
        taken.extend(made_names);
        already_outlined.extend(made);
        // The caller's loops moved out: what it gained was answered for a body
        // it does not have.
        if moved > 0 {
            gaining.forget(id);
        }
    }
}

impl LoopMove {
    /// A body a loop may leave: one compiled once, from source, in this program.
    ///
    /// A constructor or a destructor runs once per object, its loops filling or
    /// emptying it: a copy of such a loop costs its size and gains nothing.
    fn may_leave(f: &HirFunction) -> bool {
        let lifecycle = matches!(
            f.kind,
            HirFunctionKind::Constructor { .. } | HirFunctionKind::Destructor { .. }
        );
        !lifecycle
            && !f.is_native
            && !f.is_template_body
            && !f.carried_body
            && f.async_frame.is_none()
            && f.closure_env.is_none()
    }
}
