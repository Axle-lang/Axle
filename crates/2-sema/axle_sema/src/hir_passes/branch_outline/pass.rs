//! The split itself: which functions are candidates, and the loop that moves
//! each one's first admitted region out.

use axle_common::limits;
use axle_hir::{HirFunction, HirProgram, InlineRequest};

use crate::hir_analyses::inline_decision::kept_out_of_line;
use crate::hir_analyses::{arena_usage, may_throw, template_body};

use super::{extract, region};

/// Split every candidate's first admitted region out of it.
///
/// The candidate filter and the region scan read `is_template_body`,
/// `uses_arena` and `may_throw`, whose official stamps come from `run_analyses`
/// after this pass. They are taken here, from the same analyses, so the verdicts
/// do not depend on which earlier transform happened to compute them; the final
/// stamps supersede these for every later reader.
pub(crate) fn run(program: &mut HirProgram) {
    template_body::run(program);
    arena_usage::compute(program);
    may_throw::compute(program);
    let plans: Vec<_> = program
        .functions
        .iter()
        .enumerate()
        .filter(|(_, f)| is_candidate(f))
        .filter_map(|(index, f)| region::find(program, f).map(|r| (index, r)))
        .collect();
    if plans.is_empty() {
        return;
    }
    let mut ids = program.take_node_id_allocator();
    for (index, region) in &plans {
        extract::split(program, *index, region, &mut ids);
    }
    program.restore_node_id_allocator(ids);
}

/// Whether `f` is a body worth splitting: one some inline tier may fold into
/// its callers, and whose frame a call can reproduce.
///
/// The size gate is the body's own statement count at the hint threshold, not
/// `inline_decision`'s expanded count: a body past every tier is never folded,
/// so nothing is kept small by splitting it, and the question here is the body
/// as written — the region leaves it before any callee is folded in.
fn is_candidate(f: &HirFunction) -> bool {
    let folds = f.inline_request == InlineRequest::Always
        || f.body.stmt_count() <= limits::INLINE_HINT_STMT_THRESHOLD;
    folds
        && !kept_out_of_line(f)
        && !f.is_native
        && !f.is_async
        && f.async_frame.is_none()
        && !f.is_template_body
        && !f.carried_body
        && !f.uses_arena
        && !f.may_throw
}
