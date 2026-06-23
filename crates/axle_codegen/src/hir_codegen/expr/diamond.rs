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
use axle_hir::HirExpr;
use inkwell::basic_block::BasicBlock;
use inkwell::types::BasicTypeEnum;
use inkwell::values::{BasicValue, BasicValueEnum};

/// Land at `merge_bb` (the builder is already positioned there)
/// and synthesise the φ-node that joins a 2-branch diamond.
///
/// Each branch is described by `(value, exit_bb)`:
/// - `Some(_)` / `Some(_)` — branch produced a value at `exit_bb`.
/// - `None`   / `None`     — branch terminated early (return, throw,
///   break) and never reached `merge_bb`.
///
/// Three live shapes:
/// - both branches live → 2-incoming φ.
/// - exactly one branch live → 1-incoming φ (the value mirrors the
///   live arm).
/// - both branches dead → merge is unreachable; cap with
///   `unreachable` and return a zero of `ty` so the caller's slot
///   is still type-correct.
///
/// A live branch with no exit block is a sema/codegen bug (the
/// branch yielded a value but the block holding it disappeared).
/// We surface it as a typed `Internal` error rather than panic.
pub(in crate::hir_codegen) fn seal_branches_with_phi<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    ty: BasicTypeEnum<'ctx>,
    t_val: Option<BasicValueEnum<'ctx>>,
    t_exit: Option<BasicBlock<'ctx>>,
    e_val: Option<BasicValueEnum<'ctx>>,
    e_exit: Option<BasicBlock<'ctx>>,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    match (t_val, e_val) {
        (Some(tv), Some(ev)) => both_branches_phi(cg, ty, (tv, t_exit), (ev, e_exit)),
        (Some(v), None) => single_incoming_phi(cg, ty, v, t_exit, labels::DIAG_BRANCH_THEN),
        (None, Some(v)) => single_incoming_phi(cg, ty, v, e_exit, labels::DIAG_BRANCH_ELSE),
        (None, None) => {
            cg.mcg.builder.build_unreachable()?;
            Ok(cg.zero_of(ty))
        }
    }
}

/// Both branches reached `merge_bb` — join them with a 2-incoming φ.
/// Rejects a then/else type mismatch (a sema bug) and skips the φ
/// entirely when both arms yield the identical SSA value (`cond ? v :
/// v`): the value's definition dominates the branch, hence the merge,
/// so the bare value is already valid there — sparing LLVM SimplifyCFG
/// a pass and keeping the pre-`-O1` IR lean.
fn both_branches_phi<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    ty: BasicTypeEnum<'ctx>,
    then: (BasicValueEnum<'ctx>, Option<BasicBlock<'ctx>>),
    els: (BasicValueEnum<'ctx>, Option<BasicBlock<'ctx>>),
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let (tv, t_exit) = then;
    let (ev, e_exit) = els;
    if tv.get_type() != ev.get_type() {
        return Err(internal_err(msg::diamond_type_mismatch(
            tv.get_type(),
            ev.get_type(),
        )));
    }
    let t_exit = require_branch_exit(t_exit, labels::DIAG_BRANCH_THEN)?;
    let e_exit = require_branch_exit(e_exit, labels::DIAG_BRANCH_ELSE)?;
    if tv == ev {
        return Ok(tv);
    }
    let phi = cg.mcg.builder.build_phi(ty, labels::LL_IFX_PHI)?;
    phi.add_incoming(&[
        (&tv as &dyn BasicValue<'ctx>, t_exit),
        (&ev as &dyn BasicValue<'ctx>, e_exit),
    ]);
    Ok(phi.as_basic_value())
}

/// Build a φ-node with a single incoming. Shared by the two
/// "exactly-one-live-branch" cases of [`seal_branches_with_phi`].
pub(in crate::hir_codegen) fn single_incoming_phi<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    ty: BasicTypeEnum<'ctx>,
    value: BasicValueEnum<'ctx>,
    exit: Option<BasicBlock<'ctx>>,
    branch_name: &'static str,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let exit = require_branch_exit(exit, branch_name)?;
    let phi = cg.mcg.builder.build_phi(ty, labels::LL_IFX_PHI)?;
    phi.add_incoming(&[(&value as &dyn BasicValue<'ctx>, exit)]);
    Ok(phi.as_basic_value())
}

/// Convert `Option<BasicBlock>` to `BasicBlock`, surfacing a typed
/// Internal error when a branch claims to have produced a value
/// without a live exit block. Surfaces as a Diagnostic instead of
/// an `expect()` panic so a sema bug doesn't crash the compiler.
pub(in crate::hir_codegen) fn require_branch_exit<'ctx>(
    exit: Option<BasicBlock<'ctx>>,
    branch_name: &'static str,
) -> Result<BasicBlock<'ctx>, CodegenError> {
    exit.ok_or_else(|| internal_err(msg::diamond_branch_without_exit(branch_name)))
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
    cg.mcg.builder.position_at_end(entry_bb);
    let val = cg.lower_expr(expr)?;
    if cg.current_block_is_terminated() {
        return Ok((None, None));
    }
    // When the diamond's result is a tagged `Nullable<value-primitive>`,
    // each branch value must be lifted into the `{ i1, T }` struct before
    // the φ joins them — a bare scalar arm (`… : value`) or the `null`
    // literal arm would otherwise disagree with the struct φ type. A no-op
    // for every non-nullable result. Emitted here, in the branch block,
    // before the branch to the merge.
    let val = crate::hir_codegen::nullable::coerce_nullable_boundary(cg, result_ty, val)?;
    let exit = cg.mcg.builder.get_insert_block();
    cg.mcg.builder.build_unconditional_branch(merge_bb)?;
    Ok((Some(val), exit))
}
