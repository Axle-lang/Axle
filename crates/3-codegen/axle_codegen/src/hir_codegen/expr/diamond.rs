//! Reusable 2-way control-flow diamond helpers.
//!
//! Centralises the "branch on cond → then-bb / else-bb → join at
//! merge-bb with a phi" pattern. Used by `expr/control.rs` for
//! ternary / if-expr / null-coalesce, and available to any other
//! lowering site that needs a value-producing diamond with proper
//! early-terminator handling (`return` / `throw` / `break` in a
//! branch yields a phi with one fewer incoming).

use super::ProgramCodegen;
use crate::error::{internal_err, msg, CodegenError};
use crate::labels;
use axle_codegen_kernel::Diamond;
use axle_hir::HirExpr;
use inkwell::basic_block::BasicBlock;
use inkwell::types::BasicTypeEnum;
use inkwell::values::BasicValueEnum;

/// Land at `merge_bb` (the builder is already positioned there)
/// and synthesise the φ-node that joins a 2-branch diamond.
///
/// Each branch is described by `(value, exit_bb)`:
/// - `Some(_)` / `Some(_)` — branch produced a value at `exit_bb`.
/// - `None`   / `None`     — branch terminated early (return, throw,
///   break) and never reached `merge_bb`.
///
/// The φ mechanics live in [`axle_codegen_kernel::Diamond::seal`]; this
/// wrapper keeps the one HIR-informed guard — the then/else type
/// agreement check, whose diagnostic renders the two LLVM types — before
/// delegating the pure assembly.
pub(in crate::hir_codegen) fn seal_branches_with_phi<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    ty: BasicTypeEnum<'ctx>,
    t_val: Option<BasicValueEnum<'ctx>>,
    t_exit: Option<BasicBlock<'ctx>>,
    e_val: Option<BasicValueEnum<'ctx>>,
    e_exit: Option<BasicBlock<'ctx>>,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    // Both arms live and disagreeing on type is a sema bug; surface the
    // richer type-formatted diagnostic here rather than in the kernel.
    if let (Some(tv), Some(ev)) = (t_val, e_val) {
        if tv.get_type() != ev.get_type() {
            return Err(internal_err(msg::diamond_type_mismatch(
                tv.get_type(),
                ev.get_type(),
            )));
        }
    }
    Ok(Diamond::seal(
        &cg.ir(),
        ty,
        (t_val, t_exit),
        (e_val, e_exit),
        labels::LL_IFX_PHI,
    )?)
}

/// Position at `entry_bb`, lower the branch expression, and bridge
/// the exit block to `merge_bb` unless the branch already terminated
/// (inner `return` / `throw` / `break`). Returns `(value, exit_bb)`
/// pairs where both fields are `None` for a branch that terminated
/// before producing a value.
pub(in crate::hir_codegen) fn lower_branch_expr<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    entry_bb: BasicBlock<'ctx>,
    expr: &HirExpr,
    merge_bb: BasicBlock<'ctx>,
    result_ty: &axle_hir::HirType,
) -> Result<(Option<BasicValueEnum<'ctx>>, Option<BasicBlock<'ctx>>), CodegenError> {
    cg.ir().position(entry_bb);
    let val = cg.lower_expr(expr)?;
    if cg.current_block_is_terminated() {
        return Ok((None, None));
    }
    // Sema's `TernaryBranch` assignability accepts a branch narrower than the
    // diamond's result type (`c ? aI64 : bI32` stamps the ternary `i64` off
    // the then-branch, leaving the else-branch `i32`) without wrapping the
    // branch in a `Cast`. The φ needs both incomings at the exact
    // `result_ty` width, so coerce each branch here — the same reason
    // `match_expr` / `null_coalesce` coerce their arm / fallback. A no-op when
    // the branch already matches (equal width, or a pointer-shaped result).
    let val = super::numeric::coerce_numeric(cg, val, result_ty)?;
    // When the diamond's result is a tagged `Nullable<value-primitive>`,
    // each branch value must be lifted into the `{ i1, T }` struct before
    // the φ joins them — a bare scalar arm (`… : value`) or the `null`
    // literal arm would otherwise disagree with the struct φ type. A no-op
    // for every non-nullable result. Emitted here, in the branch block,
    // before the branch to the merge.
    let val = crate::hir_codegen::nullable::coerce_nullable_boundary(cg, result_ty, val)?;
    let exit = cg.ir().insert_block();
    cg.ir().br(merge_bb)?;
    Ok((Some(val), exit))
}
