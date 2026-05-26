//! `break` / `continue` lowering.
//!
//! Both consult `loop_stack` for the active target and run the
//! function-exit cleanup chain bounded to the enclosing loop's
//! frame before the unconditional branch :
//!
//! 1. Flush every `defer` body registered inside the loop body.
//! 2. Release every owned `AxleString` registered inside the loop
//!    body (`axle_string_free`).
//! 3. Emit every LLVM-side cleanup (mutex unlock, …) pushed inside
//!    the loop body.
//!
//! Without this chain a `defer` / `AxleString` / `synchronized`
//! introduced in the loop body would leak its resource on every
//! iteration that exits via `break` or `continue`.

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
    cg.flush_pending_defers_above_depth(target.defer_depth)?;
    cg.emit_owned_ffi_string_frees_above_depth(target.ffi_string_depth)?;
    cg.emit_cleanups_above_depth(target.cleanup_depth)?;
    if let Some(mark) = target.arena_mark {
        crate::hir_codegen::alloc::arena_inline::emit_arena_reset_to_mark(cg, mark)?;
    }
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
    cg.flush_pending_defers_above_depth(target.defer_depth)?;
    cg.emit_owned_ffi_string_frees_above_depth(target.ffi_string_depth)?;
    cg.emit_cleanups_above_depth(target.cleanup_depth)?;
    if let Some(mark) = target.arena_mark {
        crate::hir_codegen::alloc::arena_inline::emit_arena_reset_to_mark(cg, mark)?;
    }
    cg.mcg
        .builder
        .build_unconditional_branch(target.continue_block)?;
    Ok(())
}
