//! The basic blocks one range loop runs through.
//!
//! Entry: a stamped [`RangeLoopPlan`] and a positioned builder. Exit: the
//! blocks appended to the current function, none of them positioned on and
//! none of them terminated — every edge between them is wired by the phases
//! in [`super::lower`].

use axle_codegen_kernel::ir::Block;

use super::plan::RangeLoopPlan;
use crate::error::CodegenError;
use crate::hir_codegen::ProgramCodegen;
use crate::labels;

/// The blocks a range loop runs through.
pub(super) struct RangeBlocks<'ctx> {
    pub(super) header: Block<'ctx>,
    pub(super) body: Block<'ctx>,
    /// Present only when the body can `continue` to it — see [`Self::open`].
    pub(super) update: Option<Block<'ctx>>,
    pub(super) exit: Block<'ctx>,
}

impl<'ctx> RangeBlocks<'ctx> {
    /// Append them.
    ///
    /// The dedicated update block is appended **only** when the body can
    /// `continue` to it. Without an outer `continue` the increment folds into
    /// the body's tail, and the extra block plus its branch back to the header
    /// is dead weight at `-O0`. The flag arrives stamped by sema's
    /// `hir_analyses::loop_shape::run`, so codegen never re-walks the body to
    /// decide it.
    pub(super) fn open(
        cg: &ProgramCodegen<'ctx, '_>,
        plan: &RangeLoopPlan<'_>,
    ) -> Result<Self, CodegenError> {
        let function = cg.current_function()?;
        Ok(Self {
            header: cg.ir().append_in(function, labels::LL_FOR_HEADER),
            body: cg.ir().append_in(function, labels::LL_FOR_BODY),
            update: plan
                .body_has_outer_continue
                .then(|| cg.ir().append_in(function, labels::LL_FOR_UPDATE)),
            exit: cg.ir().append_in(function, labels::LL_FOR_EXIT),
        })
    }

    /// Where a `continue` lands: the update block when there is one, else the
    /// body's own tail.
    pub(super) fn continue_target(&self) -> Block<'ctx> {
        self.update.unwrap_or(self.body)
    }
}
