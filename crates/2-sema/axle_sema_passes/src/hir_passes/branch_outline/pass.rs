//! The split itself: which functions are candidates, and the loop that moves
//! each one's first admitted region out.

use axle_common::limits;

use axle_hir::program::{HirFunction, HirProgram};

use crate::hir_analyses::effects::body_stamps;

use super::region::Region;

/// Split every candidate's first admitted region out of it.
///
/// The candidate filter and the region scan read `is_template_body`,
/// `uses_arena` and `may_throw`, whose official stamps come from `run_analyses`
/// after this pass. They are derived here, from the same analyses, so the
/// verdicts do not depend on which earlier transform happened to compute them,
/// and recorded as current: the rows after this one that read them again
/// (`simd_multiversion`) find them standing when nothing in between touched a
/// body, and the final stamps supersede them for every later reader.
pub(crate) fn run(program: &mut HirProgram) {
    body_stamps::recompute(program);
    let plans: Vec<_> = program
        .functions
        .iter()
        .enumerate()
        .filter(|(_, f)| is_candidate(f))
        .filter_map(|(index, f)| Region::first_of(program, f).map(|r| (index, r)))
        .collect();
    if plans.is_empty() {
        return;
    }

    let mut ids = program.take_node_id_allocator();
    for (index, region) in &plans {
        region.split_out(program, *index, &mut ids);
    }
    program.restore_node_id_allocator(ids);
    // Sound only because the stamps were recomputed on entry and `push_function`
    // is the sole rewrite since: the candidate gate admits no arena, raising or
    // templated body, so what moves out carries the default stamps and the
    // caller only lost code.
    program.record_body_stamps_fresh();
}

/// Whether `f` is a body worth splitting: one some inline tier may fold into
/// its callers, and whose frame a call can reproduce.
///
/// The size gate is the body's own statement count at the hint threshold, not
/// `inline_decision`'s expanded count: a body past every tier is never folded,
/// so nothing is kept small by splitting it, and the question here is the body
/// as written — the region leaves it before any callee is folded in.
fn is_candidate(f: &HirFunction) -> bool {
    let folds = f.inline_request.folds_into_every_caller()
        || f.body.stmt_count() <= limits::INLINE_HINT_STMT_THRESHOLD;
    folds
        && !f.is_kept_out_of_line()
        && !f.is_native
        && !f.is_async
        && f.async_frame.is_none()
        && !f.is_template_body
        && !f.carried_body
        && !f.uses_arena
        && !f.may_throw()
}
