//! The pass over the program: each function that may host a moved loop, its
//! admitted moves in body order, each applied in turn.

use std::collections::HashSet;

use axle_hir_core::ids::FunctionId;
use axle_hir_core::verdict::HirFunctionKind;

use axle_hir::program::{HirFunction, HirProgram, NodeIdAllocator};

use super::journal;
use super::plan::LoopMove;
use super::select::{leaves_enough_around, outermost_loop_sizes, statements_in, HotLoops};
use crate::hir_passes::loops::simd_multiversion::gaining::GainingLoops;

/// Move every qualifying hot loop of the program into a function of its own.
/// `entered` are the functions a switch enters, which a loop calling one makes
/// hot; it is empty on the first round, before any is chosen.
pub(in crate::hir_passes::loops::simd_multiversion) fn outline_hot_loops(
    program: &mut HirProgram,
    gaining: &mut GainingLoops,
    entered: &HashSet<FunctionId>,
    ids: &mut NodeIdAllocator,
) {
    let existing = program.functions.len();

    for index in 0..existing {
        let (moves, id) = match program.functions.get(index) {
            Some(f) if LoopMove::may_leave(f) => {
                (LoopMove::all_of(program, f, gaining, entered), f.id)
            }
            _ => continue,
        };

        let moved = moves
            .into_iter()
            .enumerate()
            .filter_map(|(ordinal, planned)| {
                let (anchor, because) = (planned.anchor, planned.because);
                let moved_into = planned.apply(program, index, ordinal, ids);
                journal::file_applied(program, index, anchor, because, moved_into);
                moved_into
            })
            .count();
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

impl GainingLoops {
    /// Whether `f` is little more than the loops the vectoriser rewrites on float
    /// lanes in it: copied whole, it then costs about what its loops alone would.
    /// A larger function gains through its loops only once they have moved out.
    pub(in crate::hir_passes::loops::simd_multiversion) fn make_up_most_of(
        &mut self,
        f: &HirFunction,
    ) -> bool {
        // An upper bound first, from the shape alone: if the function holds enough
        // besides all of its loops, it holds enough besides the gaining ones, and
        // the vectoriser need not be asked.
        let all_loops: usize = outermost_loop_sizes(&f.body).into_iter().sum();
        let total = f.body.stmt_count();

        if all_loops == 0 || leaves_enough_around(total, all_loops) {
            return false;
        }

        let loops: usize = HotLoops::accepted(f, self.of(f))
            .iter()
            .map(|(_, stmt)| statements_in(stmt))
            .sum();
        loops > 0 && !leaves_enough_around(total, loops)
    }
}

/// Whether `f` is little more than the loops that call one of `entered`: copied
/// whole it costs about what those loops alone would, and spares the call a
/// moved loop would add.
pub(in crate::hir_passes::loops::simd_multiversion) fn is_little_more_than_loops_calling(
    program: &HirProgram,
    f: &HirFunction,
    entered: &HashSet<FunctionId>,
) -> bool {
    let loops: usize = HotLoops::of(program, f, &[], entered)
        .iter()
        .map(|hot| statements_in(&hot.stmt))
        .sum();
    loops > 0 && !leaves_enough_around(f.body.stmt_count(), loops)
}
