//! One iteration's body, and the arena scope it runs under.
//!
//! Entry: the body block appended but not positioned on, and the loop's
//! stamped payload. Exit: the body lowered, the loop context popped, and the
//! iteration's arena and owned-FFI-string reclamation emitted on the
//! fall-through edge — but **no** terminator: whether the tail carries the
//! induction step or branches to a dedicated update block is
//! [`super::lower`]'s to decide.

use super::plan::RangeLoopPlan;
use crate::error::CodegenError;
use crate::hir_codegen::loops::emit::{lower_iteration, IterationScope, IterationSites};
use crate::hir_codegen::ProgramCodegen;

/// Lower the body between the arena mark and its rewind, with the loop context
/// pushed so `break` / `continue` land on `sites`.
pub(super) fn emit_range_body<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    sites: IterationSites<'ctx>,
    plan: &RangeLoopPlan<'_>,
) -> Result<(), CodegenError> {
    // Sema's `loop_arena_scope` only stamps the flags once it has proved no
    // arena value outlives the iteration.
    let scope = IterationScope {
        arena_per_iteration: plan.arena_per_iteration,
        arena_finalizers_per_iteration: plan.arena_finalizers_per_iteration,
    };
    lower_iteration(cg, sites, plan.body, scope)
}
