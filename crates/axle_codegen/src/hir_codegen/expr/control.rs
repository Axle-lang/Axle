//! Control flow in expression position: `Ternary`, `If`, `Block`.
//!
//! All three produce a value and are lowered as basic-block
//! diamonds with a phi at the merge.

use super::super::optimization::branch_weights::{self, BranchProfile};
use super::ProgramCodegen;
use crate::error::{internal_err, msg, CodegenError};
use crate::labels;
use axle_hir::{HirBlock, HirExpr, HirType};
use inkwell::values::{BasicValue, BasicValueEnum};

pub(in crate::hir_codegen) fn ternary<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    cond: &HirExpr,
    then_expr: &HirExpr,
    else_expr: &HirExpr,
    result_ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    diamond(cg, cond, then_expr, else_expr, result_ty)
}

pub(in crate::hir_codegen) fn if_expr<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    cond: &HirExpr,
    then_expr: &HirExpr,
    else_expr: &HirExpr,
    result_ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    diamond(cg, cond, then_expr, else_expr, result_ty)
}

/// `lhs ?? rhs` — evaluate `lhs` once, branch on null, fall through
/// to `rhs` when null. The phi at the merge picks the live value.
/// `lhs` is evaluated *before* the branch so its potentially
/// expensive sub-expression runs at most once; `rhs` only runs on
/// the null path.
pub(in crate::hir_codegen) fn null_coalesce<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    lhs: &HirExpr,
    rhs: &HirExpr,
    result_ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let function = cg
        .mcg
        .builder
        .get_insert_block()
        .and_then(|b| b.get_parent())
        .ok_or_else(|| internal_err(msg::NO_ENCLOSING_FUNCTION))?;
    // Evaluate the (possibly nullable) lhs once. Sema enforces
    // pointer-like, so the SSA value is always a `PointerValue`.
    let lhs_val = cg.lower_expr(lhs)?;
    let lhs_ptr = match lhs_val {
        BasicValueEnum::PointerValue(p) => p,
        _ => {
            return Err(internal_err(msg::NULL_COALESCE_LHS_NOT_PTR));
        }
    };
    let lhs_block = cg
        .mcg
        .builder
        .get_insert_block()
        .ok_or_else(|| internal_err(msg::NO_ENCLOSING_FUNCTION))?;
    let coalesce_bb = cg.context.append_basic_block(function, labels::LL_IFX_ELSE);
    let merge_bb = cg
        .context
        .append_basic_block(function, labels::LL_IFX_MERGE);
    let is_null = cg
        .mcg
        .builder
        .build_is_null(lhs_ptr, labels::LL_COALESCE_IS_NULL)?;
    let br = cg
        .mcg
        .builder
        .build_conditional_branch(is_null, coalesce_bb, merge_bb)?;
    // The null path (the rare case) is taken on `true`; hint LLVM so
    // CFG layout pushes the coalesce block out of the hot path.
    branch_weights::attach(cg.context, br, BranchProfile::NullableRareCheck);

    // Coalesce branch — evaluate the fallback. Capture the actual
    // exit block (sub-expressions may push their own diamonds)
    // before jumping to merge.
    cg.mcg.builder.position_at_end(coalesce_bb);
    let rhs_val = cg.lower_expr(rhs)?;
    let rhs_exit = cg.mcg.builder.get_insert_block().unwrap_or(coalesce_bb);
    cg.branch_if_live(merge_bb)?;

    cg.mcg.builder.position_at_end(merge_bb);
    let ty = cg.mcg.type_mapper.map(result_ty)?;
    let phi = cg.mcg.builder.build_phi(ty, labels::LL_IFX_PHI)?;
    phi.add_incoming(&[(&lhs_val, lhs_block), (&rhs_val, rhs_exit)]);
    Ok(phi.as_basic_value())
}

fn diamond<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    cond: &HirExpr,
    then_expr: &HirExpr,
    else_expr: &HirExpr,
    result_ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let function = cg
        .mcg
        .builder
        .get_insert_block()
        .and_then(|b| b.get_parent())
        .ok_or_else(|| internal_err(msg::NO_ENCLOSING_FUNCTION))?;
    let c = cg.lower_expr(cond)?.into_int_value();
    let then_bb = cg.context.append_basic_block(function, labels::LL_IFX_THEN);
    let else_bb = cg.context.append_basic_block(function, labels::LL_IFX_ELSE);
    let merge_bb = cg
        .context
        .append_basic_block(function, labels::LL_IFX_MERGE);

    cg.mcg
        .builder
        .build_conditional_branch(c, then_bb, else_bb)?;

    // Guard the fall-through branch into merge against a body that
    // already terminated (inner `return`, `throw`, `break`). LLVM
    // rejects a second terminator on the same block.
    let (t_val, t_exit) = lower_branch(cg, then_bb, then_expr, merge_bb)?;
    let (e_val, e_exit) = lower_branch(cg, else_bb, else_expr, merge_bb)?;

    cg.mcg.builder.position_at_end(merge_bb);
    let ty = cg.mcg.type_mapper.map(result_ty)?;

    seal_branches_with_phi(cg, ty, t_val, t_exit, e_val, e_exit)
}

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
fn seal_branches_with_phi<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    ty: inkwell::types::BasicTypeEnum<'ctx>,
    t_val: Option<BasicValueEnum<'ctx>>,
    t_exit: Option<inkwell::basic_block::BasicBlock<'ctx>>,
    e_val: Option<BasicValueEnum<'ctx>>,
    e_exit: Option<inkwell::basic_block::BasicBlock<'ctx>>,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    match (t_val, e_val) {
        (Some(tv), Some(ev)) => {
            if tv.get_type() != ev.get_type() {
                return Err(internal_err(msg::diamond_type_mismatch(
                    tv.get_type(),
                    ev.get_type(),
                )));
            }
            let t_exit = require_branch_exit(t_exit, labels::DIAG_BRANCH_THEN)?;
            let e_exit = require_branch_exit(e_exit, labels::DIAG_BRANCH_ELSE)?;
            // `cond ? v : v` (identical SSA values — typically shared
            // constants or a read of the same local from both arms)
            // doesn't need a φ. The value's definition dominates the
            // branch itself, so it dominates the merge by transitivity.
            // Skipping spares LLVM SimplifyCFG one passes' worth of work
            // and keeps the pre-`-O1` IR lean.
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
        (Some(v), None) => single_incoming_phi(cg, ty, v, t_exit, labels::DIAG_BRANCH_THEN),
        (None, Some(v)) => single_incoming_phi(cg, ty, v, e_exit, labels::DIAG_BRANCH_ELSE),
        (None, None) => {
            cg.mcg.builder.build_unreachable()?;
            Ok(cg.zero_of(ty))
        }
    }
}

/// Build a φ-node with a single incoming. Shared by the two
/// "exactly-one-live-branch" cases of [`seal_branches_with_phi`].
fn single_incoming_phi<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    ty: inkwell::types::BasicTypeEnum<'ctx>,
    value: BasicValueEnum<'ctx>,
    exit: Option<inkwell::basic_block::BasicBlock<'ctx>>,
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
fn require_branch_exit<'ctx>(
    exit: Option<inkwell::basic_block::BasicBlock<'ctx>>,
    branch_name: &'static str,
) -> Result<inkwell::basic_block::BasicBlock<'ctx>, CodegenError> {
    exit.ok_or_else(|| internal_err(msg::diamond_branch_without_exit(branch_name)))
}

/// Position at `entry_bb`, lower the branch expression, and bridge
/// the exit block to `merge_bb` unless the branch already terminated
/// (inner `return` / `throw` / `break`). Returns `(value, exit_bb)`
/// pairs where both fields are `None` for a branch that terminated
/// before producing a value.
fn lower_branch<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    entry_bb: inkwell::basic_block::BasicBlock<'ctx>,
    expr: &HirExpr,
    merge_bb: inkwell::basic_block::BasicBlock<'ctx>,
) -> Result<
    (
        Option<BasicValueEnum<'ctx>>,
        Option<inkwell::basic_block::BasicBlock<'ctx>>,
    ),
    CodegenError,
> {
    cg.mcg.builder.position_at_end(entry_bb);
    let val = cg.lower_expr(expr)?;
    if cg.current_block_is_terminated() {
        return Ok((None, None));
    }
    let exit = cg.mcg.builder.get_insert_block();
    cg.mcg.builder.build_unconditional_branch(merge_bb)?;
    Ok((Some(val), exit))
}

/// `Block(HirBlock)` as an expression — walks the stmts and returns
/// the trailing `result` value. A block without a trailing expression
/// evaluates to `Unit` (`i8 0`).
///
/// Important: `super::dispatch_stmt::lower_block` already evaluates `block.result`
/// for its side effects on the statement path (function bodies, if-stmt
/// branches, loop bodies) where the value is discarded. In expression
/// position we own the result, so we lower the stmts on our own and
/// evaluate `result` once.
pub(in crate::hir_codegen) fn block_expr<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    block: &HirBlock,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    for stmt in &block.stmts {
        super::dispatch_stmt::lower(cg, stmt)?;
        if cg.current_block_is_terminated() {
            // Early terminator (inner `return` / `throw` / `break`).
            // Merge value is unreachable; hand back a zero of Unit so
            // callers in a phi slot still have something to store.
            return Ok(cg.unit_placeholder());
        }
    }
    match &block.result {
        Some(r) => cg.lower_expr(r),
        None => Ok(cg.unit_placeholder()),
    }
}

#[cfg(test)]
mod tests {
    use super::super::compile_hir_to_module;
    use axle_diagnostics::Span;
    use axle_hir::{
        FunctionId, HirBlock, HirExpr, HirExprKind, HirFunction, HirNodeId, HirProgram, HirStmt,
        HirStmtKind, HirType,
    };
    use inkwell::context::Context;

    fn int(v: i64) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(v),
        )
    }
    fn bool_lit(b: bool) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Bool,
            HirExprKind::BoolLiteral(b),
        )
    }

    fn wrap(ret_expr: HirExpr, ret: HirType) -> HirFunction {
        HirFunction {
            kind: axle_hir::HirFunctionKind::Free,
            id: FunctionId::new(0),
            name: "f".into(),
            params: vec![],
            return_type: ret,
            body: HirBlock::new(
                vec![HirStmt::new(
                    HirStmtKind::Return(Some(ret_expr)),
                    Span::dummy(),
                )],
                Span::dummy(),
            ),
            throws: vec![],
            is_async: false,
            is_native: false,
            locals: vec![],
            span: Span::dummy(),
            fp_mode: axle_hir::FpMode::default(),
            may_throw: false,
            uses_arena: false,
            ctor_inits_all: false,
            effective_return_type: HirType::Unit,
            inline_hint: axle_hir::InlineHint::default(),
        }
    }

    #[test]
    fn ternary_returns_phi() {
        let t = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Ternary(axle_hir::HirConditional {
                cond: Box::new(bool_lit(true)),
                then_expr: Box::new(int(1)),
                else_expr: Box::new(int(2)),
            }),
        );
        let mut hir = HirProgram::new();
        hir.push_function(wrap(t, HirType::I32));
        let ctx = Context::create();
        compile_hir_to_module(&hir, &ctx, "t")
            .unwrap()
            .verify()
            .unwrap();
    }

    #[test]
    fn if_as_expression_returns_phi() {
        let i = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::If(axle_hir::HirConditional {
                cond: Box::new(bool_lit(false)),
                then_expr: Box::new(int(10)),
                else_expr: Box::new(int(20)),
            }),
        );
        let mut hir = HirProgram::new();
        hir.push_function(wrap(i, HirType::I32));
        let ctx = Context::create();
        compile_hir_to_module(&hir, &ctx, "t")
            .unwrap()
            .verify()
            .unwrap();
    }

    #[test]
    fn block_expression_with_tail() {
        let b = HirBlock::with_result(vec![], int(7), Span::dummy());
        let e = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Block(Box::new(b)),
        );
        let mut hir = HirProgram::new();
        hir.push_function(wrap(e, HirType::I32));
        let ctx = Context::create();
        compile_hir_to_module(&hir, &ctx, "t")
            .unwrap()
            .verify()
            .unwrap();
    }
}
