//! `if` / `else` / `else-if` statement lowering.
//!
//! Emits a 2-or-3-block diamond. When the source has no `else`
//! and no `else if`, the false-edge branches straight to the
//! merge block — no empty `if.else` BB.

use super::dispatcher;
use super::ProgramCodegen;
use crate::error::CodegenError;
use crate::labels;
use axle_hir::{HirBlock, HirExpr, HirStmt};

pub(in crate::hir_codegen) fn lower_if<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    condition: &HirExpr,
    then_block: &HirBlock,
    else_block: Option<&HirBlock>,
    else_if: Option<&HirStmt>,
) -> Result<(), CodegenError> {
    let function = cg.current_function()?;
    let cond = dispatcher::lower_expr(cg, condition)?.into_int_value();

    // If the source has no `else` and no `else if` arm, the cond's
    // false-edge can branch directly to the merge BB — there's no
    // body to lower. Saves an empty `if.else` BB whose only
    // instruction would be an unconditional branch to merge.
    let has_else_arm = else_block.is_some() || else_if.is_some();
    let then_bb = cg.context.append_basic_block(function, labels::LL_IF_THEN);
    let else_bb = if has_else_arm {
        Some(cg.context.append_basic_block(function, labels::LL_IF_ELSE))
    } else {
        None
    };
    // `merge_bb` is freshly allocated and never shared with a sibling
    // `if` site — every call appends a new block. The `unreachable`
    // insertion below relies on that ownership: a shared merge_bb
    // would let one `if`'s termination decision invalidate a
    // sibling's branch target.
    let merge_bb = cg.context.append_basic_block(function, labels::LL_IF_MERGE);

    cg.mcg
        .builder
        .build_conditional_branch(cond, then_bb, else_bb.unwrap_or(merge_bb))?;

    cg.mcg.builder.position_at_end(then_bb);
    dispatcher::lower_block(cg, then_block)?;
    if !cg.current_block_is_terminated() {
        cg.mcg.builder.build_unconditional_branch(merge_bb)?;
    }

    if let Some(else_bb) = else_bb {
        cg.mcg.builder.position_at_end(else_bb);
        if let Some(eb) = else_block {
            dispatcher::lower_block(cg, eb)?;
        } else if let Some(ei) = else_if {
            dispatcher::lower(cg, ei)?;
        }
        if !cg.current_block_is_terminated() {
            cg.mcg.builder.build_unconditional_branch(merge_bb)?;
        }
    }

    // merge — leave the builder positioned at it even if both
    // branches returned; a later stmt will put instructions in the
    // merge, and if it stays empty LLVM verify will catch an
    // unterminated block. We insert an unreachable if needed.
    cg.mcg.builder.position_at_end(merge_bb);
    if merge_bb.get_first_use().is_none() {
        cg.mcg.builder.build_unreachable()?;
    }
    Ok(())
}
