//! Control flow in expression position: `Ternary`, `??` and `Block`.
//!
//! Ternary and `??` are basic-block diamonds with a φ at the merge (`??` is a
//! `select` when sema stamped it branchless); `Block` lowers its statements in
//! place.

use axle_hir::{HirBlock, HirConditional, HirExpr, HirNullCoalesce, HirType};

use axle_codegen_kernel::ir::Value;
use axle_codegen_kernel::regions::{
    CondBranch, CondBranchLabels, CondGuard, CondGuardLabels, GuardedEdge,
};

use super::{dispatch_stmt, numeric, ProgramCodegen};
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::nullable::{self, NullTest};
use crate::hir_codegen::optimization::metadata::branch_weights::{self, BranchProfile};
use crate::labels;

/// Lowers `lhs ?? rhs` branchlessly or by branching, as the sema-stamped
/// `nc.branchless` says. It is set only when `rhs` is side-effect-free and
/// non-trapping, which makes a `select` that evaluates both arms sound.
pub(in crate::hir_codegen) fn null_coalesce<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    nc: &HirNullCoalesce,
    result_ty: &HirType,
) -> Result<Value<'ctx>, CodegenError> {
    if nc.branchless {
        null_coalesce_select(cg, nc, result_ty)
    } else {
        null_coalesce_branch(cg, nc, result_ty)
    }
}

/// Branchless `lhs ?? rhs` as `select present, lhs, rhs`, both operands
/// evaluated. It emits no block, so the value stays in a register across a hot
/// loop instead of a `cond-br` + φ. A tagged `{ i1, T }` selects on its present
/// flag, an opaque pointer on `!= null`.
fn null_coalesce_select<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    nc: &HirNullCoalesce,
    result_ty: &HirType,
) -> Result<Value<'ctx>, CodegenError> {
    let (lhs, rhs) = (&*nc.lhs, &*nc.rhs);
    let lhs_val = cg.lower_expr(lhs)?;
    // Widens `i64_null ?? -1`'s `i32` fallback; a no-op for pointer results.
    let rhs_val = cg.lower_expr(rhs)?;
    let rhs_val = numeric::coerce_numeric(cg, rhs_val, &rhs.ty, result_ty)?;
    let (present, live_lhs) = nullable::test_and_value(cg, &lhs.ty, lhs_val, NullTest::Present)?;
    Ok(cg
        .ir()
        .select(present, live_lhs, rhs_val, labels::LL_COALESCE_SELECT)?)
}

/// Branching `lhs ?? rhs`: `lhs` is evaluated once before the branch, and `rhs`
/// runs only on the null path, the lowering chosen when `rhs` may have a side
/// effect or trap. The φ at the merge picks the live value.
fn null_coalesce_branch<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    nc: &HirNullCoalesce,
    result_ty: &HirType,
) -> Result<Value<'ctx>, CodegenError> {
    let (lhs, rhs) = (&*nc.lhs, &*nc.rhs);
    // Reduced to the null test and the value flowing on the non-null edge.
    let lhs_val = cg.lower_expr(lhs)?;
    let (is_null, live_lhs) = nullable::test_and_value(cg, &lhs.ty, lhs_val, NullTest::Absent)?;

    let guard = CondGuard::open(
        &cg.ir(),
        is_null,
        GuardedEdge::WhenTrue,
        CondGuardLabels {
            work: labels::LL_IFX_ELSE,
            join: labels::LL_IFX_MERGE,
        },
    )?;
    branch_weights::attach_flipped(cg.md(), guard.branch(), BranchProfile::NullCheck)?;

    // A fallback that early-terminates (a block ending in `return` / `throw` /
    // `break`) never reaches the merge and owes no φ incoming; the region reads
    // that from the builder.
    let rhs_val = cg.lower_expr(rhs)?;
    // The φ needs both incomings at the exact result width, and sema accepts a
    // narrower fallback (`i64_null ?? -1`). A no-op for pointer results.
    let rhs_val = numeric::coerce_numeric(cg, rhs_val, &rhs.ty, result_ty)?;

    let ty = cg.mcg.type_mapper.map(result_ty)?;
    Ok(guard.seal(&cg.ir(), ty, rhs_val, live_lhs, labels::LL_IFX_PHI)?)
}

/// `cond ? then : else`: a two-way region joined by a φ.
///
/// The blocks and the branch are [`CondBranch`]'s; what stays here is what the
/// kernel has no view on: each arm's value must reach the φ at the diamond's
/// result type, and two live arms disagreeing on it is a sema bug that deserves a
/// diagnostic naming both.
pub(in crate::hir_codegen) fn lower_diamond<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    diamond: &HirConditional,
    result_ty: &HirType,
) -> Result<Value<'ctx>, CodegenError> {
    let c = cg.lower_cond(&diamond.cond)?;
    let region = CondBranch::open(
        &cg.ir(),
        c,
        CondBranchLabels {
            then: labels::LL_IFX_THEN,
            els: labels::LL_IFX_ELSE,
            join: labels::LL_IFX_MERGE,
        },
    )?;

    let then_val = lower_arm(cg, &diamond.then_expr, result_ty)?;
    let region = region.otherwise(&cg.ir(), then_val)?;
    let else_val = lower_arm(cg, &diamond.else_expr, result_ty)?;

    refuse_arm_type_mismatch(then_val, else_val)?;
    let ty = cg.mcg.type_mapper.map(result_ty)?;
    Ok(region.seal(&cg.ir(), ty, else_val, labels::LL_IFX_PHI)?)
}

/// Lowers one arm at the builder's position and brings its value to the
/// diamond's result type; `None` when the arm terminated on its own (an inner
/// `return`, `throw` or `break` reaches no join).
///
/// Two coercions, both emitted inside the arm's block. Sema's `TernaryBranch`
/// assignability accepts an arm narrower than the result (`c ? aI64 : bI32`
/// stamps the ternary `i64` off the then-arm and leaves the else-arm `i32`)
/// without a `Cast`, so the width is matched here, as `match_expr` and
/// `null_coalesce` do. And when the result is a tagged
/// `Nullable<value-primitive>`, a bare scalar arm or a `null` literal is lifted
/// into the `{ i1, T }` struct, or it would disagree with the φ's type.
fn lower_arm<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    expr: &HirExpr,
    result_ty: &HirType,
) -> Result<Option<Value<'ctx>>, CodegenError> {
    let val = cg.lower_expr(expr)?;
    if cg.current_block_is_terminated() {
        return Ok(None);
    }

    let val = numeric::coerce_numeric(cg, val, &expr.ty, result_ty)?;
    let val = nullable::lift_into_slot(cg, result_ty, &expr.ty, val)?;
    Ok(Some(val))
}

/// Two live arms must reach the φ at one type.
///
/// The kernel refuses the mismatch too, but can only name the φ; this one
/// renders both LLVM types, which says *which* arm drifted. A terminated arm
/// contributes no incoming and cannot disagree.
fn refuse_arm_type_mismatch(
    then_val: Option<Value<'_>>,
    else_val: Option<Value<'_>>,
) -> Result<(), CodegenError> {
    if let (Some(t), Some(e)) = (then_val, else_val) {
        if t.repr() != e.repr() {
            return Err(internal_err(msg::diamond_type_mismatch(t.repr(), e.repr())));
        }
    }
    Ok(())
}

/// `Block(HirBlock)` as an expression: its statements, then the trailing
/// `result` value.
///
/// `dispatch_stmt::lower_block` evaluates `block.result` for side effects only,
/// on the statement path where the value is discarded. In expression position
/// the result is the value, so the statements are lowered here and `result` is
/// evaluated once.
pub(in crate::hir_codegen) fn block_expr<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    block: &HirBlock,
    result_ty: &axle_hir::HirType,
) -> Result<Value<'ctx>, CodegenError> {
    for stmt in &block.stmts {
        dispatch_stmt::lower(cg, stmt)?;
        if cg.current_block_is_terminated() {
            // The merge value is unreachable but the caller needs something for
            // its φ or slot: a zero of the block's **own** type, since a `Unit`
            // `i8` handed to an `i32` slot is a wrong-width dead store that looks
            // like a live one.
            let llvm_ty = cg.mcg.type_mapper.map(result_ty)?;
            return Ok(cg.zero_of(llvm_ty));
        }
    }
    match &block.result {
        Some(r) => cg.lower_expr(r),
        // No trailing expression: `Unit`, or every path diverged and the value is
        // unreachable, typed for the reason above.
        None => {
            let llvm_ty = cg.mcg.type_mapper.map(result_ty)?;
            Ok(cg.zero_of(llvm_ty))
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir::{
        HirBlock, HirExpr, HirExprKind, HirFunction, HirNodeId, HirProgram, HirStmt, HirStmtKind,
        HirType, StringId,
    };

    use axle_codegen_kernel::ir::Context;

    use crate::hir_codegen::expr::compile_hir_to_module;

    fn int(v: i128) -> HirExpr {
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
        let ctx = Context::new();
        compile_hir_to_module(&hir, &ctx, "t")
            .unwrap()
            .verify()
            .unwrap();
    }

    /// A `??` whose `rhs` early-terminates (a block ending in `return`) must not
    /// feed the dead rhs edge into the merge φ, or its predecessor set disagrees
    /// with the CFG and `verify()` rejects the function.
    #[test]
    fn null_coalesce_rhs_returns_verifies() {
        let lhs = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::String,
            HirExprKind::StringLiteral(StringId::new(0)),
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
        let ctx = Context::new();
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
        let ctx = Context::new();
        compile_hir_to_module(&hir, &ctx, "t")
            .unwrap()
            .verify()
            .unwrap();
    }
}
