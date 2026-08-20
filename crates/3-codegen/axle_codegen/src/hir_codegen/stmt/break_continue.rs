//! `break` / `continue` lowering.
//!
//! Both leave the enclosing loop through the same unwind sequence,
//! written once in [`unwind_to_loop_edge`]; the two entry points differ
//! only in which of the loop's blocks they branch to and which
//! "outside a loop" diagnostic they raise.

use super::ProgramCodegen;
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::alloc::arena_inline;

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
/// loop body acquired first.
///
/// The steps run in this order because the order is observable, and
/// releasing in the wrong one is a use-after-release rather than a
/// cosmetic difference:
///
/// 1. `finally` bodies of try-constructs nested inside the loop — user
///    code, and a `finally` that exits abruptly seals the block and
///    supersedes this transfer entirely, hence the terminator re-check
///    right after it.
/// 2. `defer` bodies registered inside the loop — also user code, and
///    it may still read the bindings the releases below invalidate.
///    Running them before the `synchronized` unlock is what makes
///    `synchronized (m) { defer X; break; }` run `X` under the lock,
///    matching what the same body would observe on `return`.
/// 3. owned-`AxleString` frees, then the LLVM-side cleanups (the
///    `synchronized` unlock): the mutex is released last of the
///    resources, so nothing the loop body owned is torn down while
///    another thread could already be inside the critical section.
/// 4. the per-iteration arena rewind, which reclaims in bulk whatever
///    the steps above may still have been reading.
///
/// Each step is bounded by the matching depth snapshot `push_loop_context`
/// took when the loop was pushed, so only what the loop body itself
/// registered is released — an englobing `synchronized` fires on its own
/// exit path.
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
    cg.flush_pending_defers_above_depth(target.defer_depth)?;
    cg.emit_owned_ffi_string_frees_above_depth(target.ffi_string_depth)?;
    cg.emit_cleanups_above_depth(target.cleanup_depth)?;
    // This iteration's registered teardowns, before the rewind that recycles
    // the chunks they live in. `break` and `continue` are exit edges of the
    // per-iteration scope exactly as the back-edge is, so the pair has to fire
    // on all three or a loop that breaks early leaves a registration pointing
    // into storage the next allocation hands out.
    if let Some(at) = target.arena_finalizer_mark {
        crate::hir_codegen::alloc::arena_finalizer::emit_run_to(cg, at)?;
    }
    if let Some(mark) = target.arena_mark {
        arena_inline::emit_arena_reset_to_mark(cg, mark)?;
    }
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
