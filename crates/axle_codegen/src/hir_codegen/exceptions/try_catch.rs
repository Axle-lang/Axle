//! `try { … } catch e : T { … }` orchestrator.

use super::dispatch::{
    emit_catch_handlers, emit_dispatch_chain, emit_rethrow_tail, emit_try_body_with_scope,
};
use super::try_layout::TryCatchLayout;
use crate::error::CodegenError;
use crate::hir_codegen::ProgramCodegen;
use axle_hir::{HirBlock, HirCatchClause};

pub(in crate::hir_codegen) fn lower_try_catch<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    try_block: &HirBlock,
    catches: &[HirCatchClause],
    finally: Option<&HirBlock>,
) -> Result<(), CodegenError> {
    let function = cg.current_function()?;
    let layout = TryCatchLayout::allocate(cg, function, catches.len(), finally.is_some())?;

    // Push the `finally` body so abrupt exits (`return` / `break` /
    // `continue` / a `throw` escaping a catch body) inside the try and
    // catch bodies run it on their way out — see
    // `emit_finallies_above_depth`. Cloned because `EmitState` is
    // `'ctx`-only. Popped *before* the finally body is itself emitted
    // (inline at the rethrow tail and in `finally_bb`) so a `throw` /
    // `return` inside `finally` propagates to the OUTER construct
    // rather than re-entering this one.
    if let Some(fb) = finally {
        cg.state.scopes.finally_stack.push(fb.clone());
    }

    emit_try_body_with_scope(cg, &layout, try_block)?;
    emit_dispatch_chain(cg, function, &layout, catches)?;
    // Catch bodies are lowered with the finally frame still active so
    // an abrupt exit inside one runs this construct's `finally`.
    emit_catch_handlers(cg, &layout, catches)?;

    if finally.is_some() {
        cg.state.scopes.finally_stack.pop();
    }

    // No-catch-matched tail: emit `finally` inline, then propagate the
    // pending exception (held in the slots, not the thread-local).
    emit_rethrow_tail(cg, &layout, finally)?;

    // Normal completion (try fall-through + each catch fall-through)
    // routes here: run the `finally` body once, then merge at `exit_bb`.
    if let (Some(fb), Some(finally_bb)) = (finally, layout.finally_bb) {
        cg.mcg.builder.position_at_end(finally_bb);
        crate::hir_codegen::dispatch_stmt::lower_block(cg, fb)?;
        cg.branch_if_live(layout.exit_bb)?;
    }

    cg.mcg.builder.position_at_end(layout.exit_bb);
    Ok(())
}
