//! `try { … } catch (T e) { … }` orchestrator.

use super::super::ProgramCodegen;
use super::dispatch::{
    emit_catch_handlers, emit_dispatch_chain, emit_rethrow_tail, emit_try_body_with_scope,
};
use super::try_layout::TryCatchLayout;
use crate::error::CodegenError;
use axle_hir::{HirBlock, HirCatchClause};

pub(in crate::hir_codegen) fn lower_try_catch<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    try_block: &HirBlock,
    catches: &[HirCatchClause],
) -> Result<(), CodegenError> {
    let function = cg.current_function()?;
    let layout = TryCatchLayout::allocate(cg, function, catches.len())?;

    emit_try_body_with_scope(cg, &layout, try_block)?;
    emit_dispatch_chain(cg, function, &layout, catches)?;
    emit_rethrow_tail(cg, &layout)?;
    emit_catch_handlers(cg, &layout, catches)?;

    cg.mcg.builder.position_at_end(layout.exit_bb);
    Ok(())
}
