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
    let cond = cg.lower_int(condition)?;

    // If the source has no `else` and no `else if` arm, the cond's
    // false-edge can branch directly to the merge BB — there's no
    // body to lower. Saves an empty `if.else` BB whose only
    // instruction would be an unconditional branch to merge.
    let has_else_arm = else_block.is_some() || else_if.is_some();
    // Append the blocks and the conditional branch in one plumbing
    // burst, then release the builder so the branch bodies can lower
    // through `&mut cg`. `merge_bb` is freshly allocated and never
    // shared with a sibling `if` site; the `unreachable` insertion
    // below relies on that ownership.
    let (else_bb, merge_bb) = {
        let fb = cg.ir();
        let then_bb = fb.append(labels::LL_IF_THEN)?;
        let else_bb = if has_else_arm {
            Some(fb.append(labels::LL_IF_ELSE)?)
        } else {
            None
        };
        let merge_bb = fb.append(labels::LL_IF_MERGE)?;
        fb.cond_br(cond, then_bb, else_bb.unwrap_or(merge_bb))?;
        fb.position(then_bb);
        (else_bb, merge_bb)
    };
    dispatcher::lower_block(cg, then_block)?;
    cg.branch_if_live(merge_bb)?;

    if let Some(else_bb) = else_bb {
        cg.ir().position(else_bb);
        if let Some(eb) = else_block {
            dispatcher::lower_block(cg, eb)?;
        } else if let Some(ei) = else_if {
            dispatcher::lower(cg, ei)?;
        }
        cg.branch_if_live(merge_bb)?;
    }

    // merge — leave the builder positioned at it even if both
    // branches returned; a later stmt will put instructions in the
    // merge, and if it stays empty LLVM verify will catch an
    // unterminated block. We insert an unreachable if needed.
    let fb = cg.ir();
    fb.position(merge_bb);
    if merge_bb.get_first_use().is_none() {
        fb.unreachable()?;
    }
    Ok(())
}
