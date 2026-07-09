//! Control flow in expression position: `Ternary`, `If`, `Block`.
//!
//! All three produce a value and are lowered as basic-block
//! diamonds with a phi at the merge.

use super::diamond::{lower_branch_expr, seal_branches_with_phi};
use super::dispatch_stmt;
use super::ProgramCodegen;
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::optimization::metadata::branch_weights::{self, BranchProfile};
use crate::labels;
use axle_hir::{HirBlock, HirExpr, HirNullCoalesce, HirType};
use inkwell::values::BasicValueEnum;

/// `lhs ?? rhs` — routes to the branchless or the branching lowering by
/// the sema-stamped `nc.branchless` flag (CONV-001: the shape decision is
/// read off the HIR, never re-derived here). `branchless` is set only when
/// `rhs` is side-effect-free and non-trapping, so a `select` that evaluates
/// both arms is sound.
pub(in crate::hir_codegen) fn null_coalesce<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    nc: &HirNullCoalesce,
    result_ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    if nc.branchless {
        null_coalesce_select(cg, &nc.lhs, &nc.rhs, result_ty)
    } else {
        null_coalesce_branch(cg, &nc.lhs, &nc.rhs, result_ty)
    }
}

/// Branchless `lhs ?? rhs` — `select present, lhs, rhs`. Both operands are
/// evaluated unconditionally: sound because sema only stamps `branchless`
/// when `rhs` is side-effect-free and non-trapping. Emits no basic block,
/// so the value stays in a register across a hot loop instead of forcing a
/// `cond-br` + phi. Mirrors the two nullable representations of the
/// branching path: a tagged `{ i1, T }` selects on its present flag, an
/// opaque pointer selects on `!= null`.
fn null_coalesce_select<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    lhs: &HirExpr,
    rhs: &HirExpr,
    result_ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let lhs_val = cg.lower_expr(lhs)?;
    // Coerce the fallback to the result width (`i64_null ?? -1` widens the
    // i32 `-1`); a no-op for pointer-shaped results (string `?? "default"`).
    let rhs_val = cg.lower_expr(rhs)?;
    let rhs_val = super::numeric::coerce_numeric(cg, rhs_val, result_ty)?;
    let (present, live_lhs) = if crate::hir_codegen::nullable::is_tagged_nullable(&lhs.ty) {
        let present = crate::hir_codegen::nullable::present_flag(cg, lhs_val)?
            .ok_or_else(|| internal_err(msg::NULLABLE_TAGGED_NOT_STRUCT))?;
        let value = crate::hir_codegen::nullable::extract_value(cg, lhs_val)?;
        (present, value)
    } else {
        let lhs_ptr = match lhs_val {
            BasicValueEnum::PointerValue(p) => p,
            _ => return Err(internal_err(msg::NULL_COALESCE_LHS_NOT_PTR)),
        };
        let present = cg.ir().is_not_null(lhs_ptr, labels::LL_COALESCE_IS_NULL)?;
        (present, lhs_val)
    };
    Ok(cg
        .ir()
        .select(present, live_lhs, rhs_val, labels::LL_COALESCE_SELECT)?)
}

/// Branching `lhs ?? rhs` — evaluate `lhs` once, branch on null, fall
/// through to `rhs` when null. The phi at the merge picks the live value.
/// `lhs` is evaluated *before* the branch so its potentially expensive
/// sub-expression runs at most once; `rhs` only runs on the null path — the
/// lowering chosen when `rhs` may have a side effect or trap.
fn null_coalesce_branch<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    lhs: &HirExpr,
    rhs: &HirExpr,
    result_ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let function = cg
        .ir()
        .insert_block()
        .and_then(|b| b.get_parent())
        .ok_or_else(|| internal_err(msg::NO_ENCLOSING_FUNCTION))?;
    // Evaluate the (possibly nullable) lhs once, then reduce it to a
    // null test plus the value that flows on the non-null edge. Two
    // representations: a tagged `Nullable<value-primitive>` is a
    // `{ i1, T }` struct whose present flag drives the test and whose
    // payload is the live value; every other nullable / pointer-like
    // lhs is an opaque pointer (null = null pointer), the value itself.
    let lhs_val = cg.lower_expr(lhs)?;
    let (is_null, live_lhs) = if crate::hir_codegen::nullable::is_tagged_nullable(&lhs.ty) {
        let present = crate::hir_codegen::nullable::present_flag(cg, lhs_val)?
            .ok_or_else(|| internal_err(msg::NULLABLE_TAGGED_NOT_STRUCT))?;
        let is_null = cg.ir().not(present, labels::LL_NULLABLE_IS_NULL)?;
        let value = crate::hir_codegen::nullable::extract_value(cg, lhs_val)?;
        (is_null, value)
    } else {
        let lhs_ptr = match lhs_val {
            BasicValueEnum::PointerValue(p) => p,
            _ => {
                return Err(internal_err(msg::NULL_COALESCE_LHS_NOT_PTR));
            }
        };
        let is_null = cg
            .mcg
            .builder
            .build_is_null(lhs_ptr, labels::LL_COALESCE_IS_NULL)?;
        (is_null, lhs_val)
    };
    let lhs_block = cg
        .ir()
        .insert_block()
        .ok_or_else(|| internal_err(msg::NO_ENCLOSING_FUNCTION))?;
    let coalesce_bb = cg.ir().append_in(function, labels::LL_IFX_ELSE);
    let merge_bb = cg.ir().append_in(function, labels::LL_IFX_MERGE);
    let br = cg.ir().cond_br(is_null, coalesce_bb, merge_bb)?;
    branch_weights::attach_flipped(cg.context, br, BranchProfile::NullCheck);

    // Coalesce branch — evaluate the fallback. The `rhs` may itself
    // early-terminate (a block-expr ending in `return` / `throw` /
    // `break`): in that case it never reaches `merge_bb`, so its edge
    // must be kept out of the phi or the phi's predecessor set
    // disagrees with the CFG and `verify()` rejects the function.
    // `branch_if_live` returns `false` exactly when the branch
    // terminated, which is also when we drop the rhs incoming.
    cg.ir().position(coalesce_bb);
    let rhs_val = cg.lower_expr(rhs)?;
    // Sema accepts a narrower fallback (`i64_null ?? -1`, the `-1` an
    // i32) by widening it to the result type; LLVM's phi needs both
    // incomings at the exact result width, so coerce the fallback here.
    // A no-op for pointer-shaped results (string `?? "default"`).
    let rhs_val = super::numeric::coerce_numeric(cg, rhs_val, result_ty)?;
    let rhs_exit = cg.ir().insert_block();
    let rhs_live = cg.branch_if_live(merge_bb)?;

    cg.ir().position(merge_bb);
    let ty = cg.mcg.type_mapper.map(result_ty)?;
    let mut phi = cg.ir().phi_seal(ty, labels::LL_IFX_PHI)?;
    // The non-null `lhs` edge always reaches `merge_bb` (the conditional
    // branch's false target), so its incoming is unconditional. The
    // `rhs` edge is added only when it actually flowed into the merge.
    match (rhs_live, rhs_exit) {
        (true, Some(exit)) => {
            phi.add_incoming(&live_lhs, lhs_block)
                .add_incoming(&rhs_val, exit);
        }
        _ => {
            phi.add_incoming(&live_lhs, lhs_block);
        }
    }
    Ok(phi.seal()?)
}

pub(in crate::hir_codegen) fn lower_diamond<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    cond: &HirExpr,
    then_expr: &HirExpr,
    else_expr: &HirExpr,
    result_ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let function = cg
        .ir()
        .insert_block()
        .and_then(|b| b.get_parent())
        .ok_or_else(|| internal_err(msg::NO_ENCLOSING_FUNCTION))?;
    let c = cg.lower_int(cond)?;
    let then_bb = cg.ir().append_in(function, labels::LL_IFX_THEN);
    let else_bb = cg.ir().append_in(function, labels::LL_IFX_ELSE);
    let merge_bb = cg.ir().append_in(function, labels::LL_IFX_MERGE);

    cg.ir().cond_br(c, then_bb, else_bb)?;

    // Guard the fall-through branch into merge against a body that
    // already terminated (inner `return`, `throw`, `break`). LLVM
    // rejects a second terminator on the same block.
    let (t_val, t_exit) = lower_branch_expr(cg, then_bb, then_expr, merge_bb, result_ty)?;
    let (e_val, e_exit) = lower_branch_expr(cg, else_bb, else_expr, merge_bb, result_ty)?;

    cg.ir().position(merge_bb);
    let ty = cg.mcg.type_mapper.map(result_ty)?;

    seal_branches_with_phi(cg, ty, t_val, t_exit, e_val, e_exit)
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
        dispatch_stmt::lower(cg, stmt)?;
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
    use crate::hir_codegen::expr::compile_hir_to_module;
    use axle_diagnostics::Span;
    use axle_hir::{
        HirBlock, HirExpr, HirExprKind, HirFunction, HirNodeId, HirProgram, HirStmt, HirStmtKind,
        HirType,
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
            name: "f".into(),
            return_type: ret,
            body: HirBlock::new(
                vec![HirStmt::new(
                    HirStmtKind::Return(Some(ret_expr)),
                    Span::dummy(),
                )],
                Span::dummy(),
            ),
            ..Default::default()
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

    /// Regression: a `??` whose `rhs` early-terminates (a block-expr
    /// ending in `return`) must not feed the dead rhs edge into the
    /// merge phi. Before the fix the phi listed `(rhs_val, rhs_exit)`
    /// even though no `br` reached `merge_bb`, so the phi's predecessor
    /// set disagreed with the CFG and `verify()` rejected the function.
    #[test]
    fn null_coalesce_rhs_returns_verifies() {
        let lhs = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::String,
            HirExprKind::StringLiteral(axle_hir::StringId::new(0)),
        );
        // rhs = { return; } — a String-typed block-expr that never
        // reaches the merge because it returns out of the function.
        let rhs_block = HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Return(None), Span::dummy())],
            Span::dummy(),
        );
        let rhs = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::String,
            HirExprKind::Block(Box::new(rhs_block)),
        );
        let coalesce = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::String,
            HirExprKind::NullCoalesce(axle_hir::HirNullCoalesce {
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
                branchless: false,
            }),
        );
        // fn f() : void { s ?? { return; }; }
        let f = HirFunction {
            name: "f".into(),
            return_type: HirType::Unit,
            body: HirBlock::new(
                vec![HirStmt::new(
                    HirStmtKind::Expression(coalesce),
                    Span::dummy(),
                )],
                Span::dummy(),
            ),
            ..Default::default()
        };
        let mut hir = HirProgram::new();
        hir.strings.push("x".into());
        hir.push_function(f);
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
