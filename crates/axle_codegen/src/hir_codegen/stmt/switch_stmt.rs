//! `switch` statement lowering — single LLVM `switch` instruction
//! with a default block and one case BB per arm.

use super::dispatcher;
use super::ProgramCodegen;
use crate::error::CodegenError;
use crate::labels;
use axle_hir::HirBlock;

pub(in crate::hir_codegen) fn lower_switch<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    value: &axle_hir::HirExpr,
    cases: &[axle_hir::HirSwitchCase],
    default: Option<&HirBlock>,
) -> Result<(), CodegenError> {
    let function = cg.current_function()?;
    let v = dispatcher::lower_expr(cg, value)?.into_int_value();

    let exit_bb = cg
        .context
        .append_basic_block(function, labels::LL_SWITCH_EXIT);
    let default_bb = cg
        .context
        .append_basic_block(function, labels::LL_SWITCH_DEFAULT);

    let mut case_blocks = Vec::with_capacity(cases.len());
    let mut case_values = Vec::new();
    for (i, c) in cases.iter().enumerate() {
        let bb = cg
            .context
            .append_basic_block(function, &labels::ll_switch_case(i));
        case_blocks.push(bb);
        for cv in &c.values {
            let lowered = dispatcher::lower_expr(cg, cv)?.into_int_value();
            case_values.push((lowered, bb));
        }
    }

    cg.mcg.builder.build_switch(v, default_bb, &case_values)?;

    for (bb, c) in case_blocks.iter().zip(cases.iter()) {
        cg.mcg.builder.position_at_end(*bb);
        dispatcher::lower_block(cg, &c.body)?;
        if !cg.current_block_is_terminated() {
            cg.mcg.builder.build_unconditional_branch(exit_bb)?;
        }
    }

    cg.mcg.builder.position_at_end(default_bb);
    if let Some(d) = default {
        dispatcher::lower_block(cg, d)?;
    }
    if !cg.current_block_is_terminated() {
        cg.mcg.builder.build_unconditional_branch(exit_bb)?;
    }

    cg.mcg.builder.position_at_end(exit_bb);
    Ok(())
}
