//! `try { … } catch e : T { … }` orchestrator.

use axle_hir::{HirBlock, HirCatchClause, Rethrow};

use super::dispatch::{
    emit_catch_handlers, emit_dispatch_chain, emit_rethrow_tail, emit_try_body_with_scope,
};
use super::finally::ActiveFinally;
use super::try_layout::TryCatchLayout;
use crate::error::CodegenError;
use crate::hir_codegen::ProgramCodegen;

/// Lower one `try / catch / finally` site.
///
/// Entry: the builder positioned wherever the statement was reached. Exit: the
/// builder on the site's `exit_bb`, every block the site opened terminated, and
/// the `finally` frame off `finally_stack`.
pub(in crate::hir_codegen) fn lower_try_catch<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    try_block: &HirBlock,
    catches: &[HirCatchClause],
    finally_block: Option<&HirBlock>,
    rethrow: Rethrow,
) -> Result<(), CodegenError> {
    let function = cg.current_function()?;
    let layout = TryCatchLayout::allocate(cg, function, catches.len(), finally_block, rethrow)?;

    // The frame is live for the try body and every catch body, so an abrupt
    // exit out of either runs this construct's `finally` on its way out.
    let active_finally = ActiveFinally::push(cg, finally_block);

    let exit_releases = emit_try_body_with_scope(cg, &layout, try_block)?;
    emit_dispatch_chain(cg, function, &layout, catches)?;
    emit_catch_handlers(cg, &layout, catches)?;

    // Popping before either of the two remaining paths lowers the body is what
    // keeps a `throw` / `return` inside `finally` bound for the OUTER
    // construct — see `finally`'s module docs.
    let finally = active_finally.pop(cg)?;

    // No-catch-matched tail: the `finally` runs, then the pending exception
    // (held in the slots, not the thread-local) propagates.
    emit_rethrow_tail(cg, &layout, &finally, exit_releases)?;
    // Normal completion — try fall-through and each catch fall-through.
    finally.emit_at_normal_completion(cg, &layout)?;

    cg.ir().position(layout.exit_bb);
    Ok(())
}
