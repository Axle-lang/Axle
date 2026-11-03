//! `break` / `continue` lowering.
//!
//! Both leave the enclosing loop through the same unwind sequence,
//! written once in [`unwind_to_loop_edge`]; the two entry points differ
//! only in which of the loop's blocks they branch to and which
//! "outside a loop" diagnostic they raise.

use super::ProgramCodegen;
use crate::error::{internal_err, msg, CodegenError};

/// Which of the enclosing loop's two edges an unwind is heading for.
/// A named pair rather than a positional `bool`, so the call site says
/// which edge it means.
enum LoopEdge {
    Break,
    Continue,
}

impl LoopEdge {
    /// Diagnostic raised when `loop_stack` is empty — sema rejects a
    /// `break` / `continue` outside a loop, so reaching this is drift.
    fn outside_loop(&self) -> &'static str {
        match self {
            LoopEdge::Break => msg::BREAK_OUTSIDE_LOOP,
            LoopEdge::Continue => msg::CONTINUE_OUTSIDE_LOOP,
        }
    }
}

/// Leave the innermost loop through `edge`, releasing everything the
/// loop body acquired first. The order is observable, not cosmetic:
///
/// 1. `finally` bodies of try-constructs nested inside the loop — user
///    code, so a `finally` that exits abruptly seals the block and
///    supersedes this transfer (hence the terminator re-check).
/// 2. the LLVM-side cleanups (the `synchronized` unlock stack), then the
///    owned-`AxleString` frees — the order `ctx::cleanup::steps` states, so a
///    step added to that list is not emitted in another order here. The two
///    touch independent state, so either sequence is sound; the list owns the
///    order.
/// 3. the per-iteration arena rewind, reclaiming in bulk whatever the
///    steps above may still have been reading.
///
/// A `defer` body registered inside the loop is not a step here —
/// `hir_passes::drop_insertion` already placed it in the HIR ahead of this
/// edge, running under the same `synchronized` lock it runs under on
/// `return`. Each step is bounded by the matching depth snapshot
/// `push_loop_context` took when the loop was pushed, so only what the loop
/// body itself registered is released.
fn unwind_to_loop_edge(cg: &mut ProgramCodegen, edge: LoopEdge) -> Result<(), CodegenError> {
    let target = cg
        .state
        .scopes
        .loop_stack
        .last()
        .copied()
        .ok_or_else(|| internal_err(edge.outside_loop()))?;
    cg.emit_finallies_above_depth(target.finally_depth)?;
    if cg.current_block_is_terminated() {
        return Ok(());
    }
    cg.emit_cleanups_above_depth(target.cleanup_depth)?;
    cg.emit_owned_ffi_string_frees_above_depth(target.ffi_string_depth)?;
    // A loop target lying outside a live catch handler abandons that handler's
    // caught object; one inside it (the loop is nested in the handler body)
    // leaves the object to the handler's own later exit — hence the snapshot.
    cg.emit_caught_exception_frees_above_depth(target.caught_exception_depth)?;
    // `break` and `continue` are exit edges of the per-iteration arena scope
    // exactly as the back-edge is, so the same teardowns-then-rewind pair has
    // to fire on all three.
    cg.emit_arena_scope_exit(target.arena_finalizer_mark, target.arena_mark)?;
    let destination = match edge {
        LoopEdge::Break => target.break_block,
        LoopEdge::Continue => target.continue_block,
    };
    cg.ir().br(destination)?;
    Ok(())
}

/// `break;` — unwind the loop body and branch to the loop's exit block.
pub(in crate::hir_codegen) fn lower_break(cg: &mut ProgramCodegen) -> Result<(), CodegenError> {
    unwind_to_loop_edge(cg, LoopEdge::Break)
}

/// `continue;` — unwind the loop body and branch to the loop's
/// back-edge block.
pub(in crate::hir_codegen) fn lower_continue(cg: &mut ProgramCodegen) -> Result<(), CodegenError> {
    unwind_to_loop_edge(cg, LoopEdge::Continue)
}
