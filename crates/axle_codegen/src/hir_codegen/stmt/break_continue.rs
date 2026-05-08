//! `break` / `continue` lowering.
//!
//! Both consult `loop_stack` for the active target and emit any
//! cleanups pushed inside the loop body (e.g. a
//! `synchronized { … break; … }` mutex unlock) before the
//! unconditional branch — without this the mutex would leak.

use super::ProgramCodegen;
use crate::error::{internal_err, msg, CodegenError};

pub(in crate::hir_codegen) fn lower_break(cg: &mut ProgramCodegen) -> Result<(), CodegenError> {
    let target = cg
        .state
        .scopes
        .loop_stack
        .last()
        .copied()
        .ok_or_else(|| internal_err(msg::BREAK_OUTSIDE_LOOP))?;
    cg.emit_cleanups_above_depth(target.cleanup_depth)?;
    cg.mcg
        .builder
        .build_unconditional_branch(target.break_block)?;
    Ok(())
}

pub(in crate::hir_codegen) fn lower_continue(cg: &mut ProgramCodegen) -> Result<(), CodegenError> {
    let target = cg
        .state
        .scopes
        .loop_stack
        .last()
        .copied()
        .ok_or_else(|| internal_err(msg::CONTINUE_OUTSIDE_LOOP))?;
    cg.emit_cleanups_above_depth(target.cleanup_depth)?;
    cg.mcg
        .builder
        .build_unconditional_branch(target.continue_block)?;
    Ok(())
}
