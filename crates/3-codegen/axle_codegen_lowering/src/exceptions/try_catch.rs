//! `try { … } catch e : T { … }` orchestrator.

use axle_hir::stmt::HirTryCatchStmt;

use super::dispatch::{
    emit_catch_handlers, emit_dispatch_chain, emit_rethrow_tail, emit_try_body_with_scope,
};
use super::finally::SiteFinally;
use super::try_layout::TryCatchLayout;
use crate::error::CodegenError;
use crate::ProgramCodegen;

/// Lower one `try / catch / finally` site.
///
/// Entry: the builder positioned wherever the statement was reached. Exit: the
/// builder on the site's `exit_bb`, and every block the site opened terminated.
pub(crate) fn lower_try_catch<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    try_catch: &HirTryCatchStmt,
) -> Result<(), CodegenError> {
    let HirTryCatchStmt {
        try_block,
        catches,
        finally_block,
        ..
    } = try_catch;
    let function = cg.current_function()?;
    let layout = TryCatchLayout::allocate(cg, function, try_catch)?;

    let exit_releases = emit_try_body_with_scope(cg, &layout, try_block)?;
    emit_dispatch_chain(cg, function, &layout, catches)?;
    emit_catch_handlers(cg, &layout, catches)?;

    let finally = SiteFinally {
        body: finally_block.as_ref(),
    };
    // No catch matched: the `finally` runs, then the pending exception (held in
    // the slots, not the thread-local) propagates.
    emit_rethrow_tail(cg, &layout, finally, exit_releases)?;
    // Try fall-through and each catch fall-through.
    finally.emit_at_normal_completion(cg, &layout)?;

    cg.ir().position(layout.exit_bb);
    Ok(())
}
