//! The basic blocks one range loop runs through.
//!
//! Entry: a stamped [`RangeLoopPlan`] and a positioned builder. Exit: the
//! blocks appended to the current function, none of them positioned on and
//! none of them terminated — every edge between them is wired by the phases
//! in [`super::lower`].

use axle_codegen_llvm_kernel::ir::Block;
use axle_codegen_llvm_kernel::regions::{LoopSkeleton, LoopSkeletonLabels};

use super::plan::RangeLoopPlan;
use crate::error::CodegenError;
use crate::labels;
use crate::ProgramCodegen;

/// Appends the blocks of a range loop, through [`LoopSkeleton`].
///
/// The dedicated update block is appended **only** when the body can
/// `continue` to it. Without an outer `continue` the increment folds into
/// the body's tail, and the extra block plus its branch back to the header
/// is dead weight at `-O0`. The flag arrives stamped by sema's
/// `hir_analyses::loop_shape::run`, so codegen never re-walks the body to
/// decide it.
pub(super) fn open_range_blocks<'ctx>(
    cg: &ProgramCodegen<'ctx, '_>,
    plan: &RangeLoopPlan<'_>,
) -> Result<LoopSkeleton<'ctx>, CodegenError> {
    let blocks = LoopSkeleton::open(
        &cg.ir(),
        LoopSkeletonLabels {
            header: labels::LL_FOR_HEADER,
            body: labels::LL_FOR_BODY,
            update: plan
                .body_has_outer_continue
                .then_some(labels::LL_FOR_UPDATE),
            exit: labels::LL_FOR_EXIT,
        },
    )?;
    Ok(blocks)
}

/// Where a `continue` lands: the update block when there is one, else the
/// body's own tail.
pub(super) fn continue_target<'ctx>(blocks: &LoopSkeleton<'ctx>) -> Block<'ctx> {
    blocks.update.unwrap_or(blocks.body)
}
