//! Control flow in expression position: `Ternary`, `??` and `Block`.
//!
//! Ternary and `??` are basic-block diamonds with a φ at the merge (`??` is a
//! `select` when sema stamped it branchless); `Block` lowers its statements in
//! place.

use axle_hir_core::ty::HirType;

use axle_hir::expr::{HirConditional, HirExpr, HirNullCoalesce};
use axle_hir::stmt::HirBlock;

use axle_codegen_llvm_kernel::ir::Value;
use axle_codegen_llvm_kernel::regions::{
    CondBranch, CondBranchLabels, CondGuard, CondGuardLabels, GuardedEdge,
};

use super::{dispatch_stmt, numeric, ProgramCodegen};
use crate::error::{internal_err, msg, CodegenError};
use crate::labels;
use crate::nullable::{self, NullTest};
use crate::optimization::metadata::branch_weights::{self, BranchProfile};

/// Lowers `lhs ?? rhs` branchlessly or by branching, as the sema-stamped
/// `nc.branchless` says. It is set only when `rhs` is side-effect-free and
/// non-trapping, which makes a `select` that evaluates both arms sound.
pub(crate) fn null_coalesce<'ctx, 'hir>(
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
pub(crate) fn lower_diamond<'ctx, 'hir>(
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
/// [`null_coalesce`] do.
///
/// And when the result is a tagged `Nullable<value-primitive>`, a bare scalar
/// arm or a `null` literal is lifted into the `{ i1, T }` struct, or it would
/// disagree with the φ's type.
fn lower_arm<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    expr: &HirExpr,
    result_ty: &HirType,
) -> Result<Option<Value<'ctx>>, CodegenError> {
    let arm_value = cg.lower_expr(expr)?;
    if cg.current_block_is_terminated() {
        return Ok(None);
    }

    let coerced = numeric::coerce_numeric(cg, arm_value, &expr.ty, result_ty)?;
    let lifted = nullable::lift_into_slot(cg, result_ty, &expr.ty, coerced)?;
    Ok(Some(lifted))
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
pub(crate) fn block_expr<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    block: &HirBlock,
    result_ty: &axle_hir_core::ty::HirType,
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
    use axle_hir_core::ids::{HirNodeId, ParamId, StringId};
    use axle_hir_core::ty::HirType;

    use axle_hir::expr::{HirExpr, HirExprKind};
    use axle_hir::program::{HirFunction, HirParameter, HirProgram};
    use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};

    use axle_codegen_llvm_kernel::ir::Context;

    use crate::expr::compile_hir_to_module;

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
            HirExprKind::Ternary(axle_hir::expr::HirConditional {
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
            HirExprKind::NullCoalesce(axle_hir::expr::HirNullCoalesce {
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

    /// A ternary on a runtime condition is a diamond: each arm is its own block and
    /// the φ at the merge carries both arm values, so neither arm is folded away.
    #[test]
    fn test_ternary_on_a_parameter_merges_its_arms_in_a_phi() {
        let cond = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Bool,
            HirExprKind::Param(ParamId::new(0)),
        );
        let ternary = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Ternary(axle_hir::expr::HirConditional {
                cond: Box::new(cond),
                then_expr: Box::new(int(1)),
                else_expr: Box::new(int(2)),
            }),
        );
        let mut f = wrap(ternary, HirType::I32);
        f.params.push(HirParameter {
            id: ParamId::new(0),
            name: "c".into(),
            ty: HirType::Bool,
            ..Default::default()
        });
        let mut hir = HirProgram::new();
        hir.push_function(f);
        let ctx = Context::new();
        let m = compile_hir_to_module(&hir, &ctx, "t").unwrap();
        m.verify().unwrap();
        let ir = m.ir_text();
        assert!(ir.contains("phi i32 "), "IR was:\n{ir}");
        assert!(ir.contains("[ 1, %"), "IR was:\n{ir}");
        assert!(ir.contains("[ 2, %"), "IR was:\n{ir}");
        assert!(!ir.contains("select"), "IR was:\n{ir}");
    }

    fn typed_int(ty: HirType, v: i128) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            ty,
            HirExprKind::IntLiteral(v),
        )
    }

    fn string_lit() -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::String,
            HirExprKind::StringLiteral(StringId::new(0)),
        )
    }

    fn cond_param() -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Bool,
            HirExprKind::Param(ParamId::new(0)),
        )
    }

    fn ternary(cond: HirExpr, then_expr: HirExpr, else_expr: HirExpr, ty: HirType) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            ty,
            HirExprKind::Ternary(axle_hir::expr::HirConditional {
                cond: Box::new(cond),
                then_expr: Box::new(then_expr),
                else_expr: Box::new(else_expr),
            }),
        )
    }

    /// `fn f(c : bool) : ret { return body; }`, so a ternary branches on a
    /// runtime value.
    fn bool_param_fn(body: HirExpr, ret: HirType) -> HirFunction {
        let mut f = wrap(body, ret);
        f.params.push(HirParameter {
            id: ParamId::new(0),
            name: "c".into(),
            ty: HirType::Bool,
            ..Default::default()
        });
        f
    }

    /// `fn f(s : String) : String { return s ?? "x"; }` with the flag the
    /// sema stamp would carry.
    fn coalesce_over_param(branchless: bool) -> HirFunction {
        let lhs = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::String,
            HirExprKind::Param(ParamId::new(0)),
        );
        let coalesce = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::String,
            HirExprKind::NullCoalesce(axle_hir::expr::HirNullCoalesce {
                lhs: Box::new(lhs),
                rhs: Box::new(string_lit()),
                branchless,
            }),
        );
        let mut f = wrap(coalesce, HirType::String);
        f.params.push(HirParameter {
            id: ParamId::new(0),
            name: "s".into(),
            ty: HirType::String,
            ..Default::default()
        });
        f
    }

    fn compile_fn(f: HirFunction) -> String {
        let mut hir = HirProgram::new();
        hir.strings.push("x".into());
        hir.push_function(f);
        let ctx = Context::new();
        let module = compile_hir_to_module(&hir, &ctx, "t").expect("function must compile");
        module.verify().expect("function IR must verify");
        module.ir_text()
    }

    /// A runtime left operand under `branchless` is a `select`, which evaluates
    /// both arms and so needs no merge φ.
    #[test]
    fn test_null_coalesce_branchless_with_a_runtime_lhs_emits_a_select() {
        let ir = compile_fn(coalesce_over_param(true));
        assert!(ir.contains("select i1"), "IR was:\n{ir}");
        assert!(!ir.contains("phi "), "IR was:\n{ir}");
    }

    /// The branching form takes the live value from a φ, never from a select.
    #[test]
    fn test_null_coalesce_branching_form_merges_through_a_phi() {
        let ir = compile_fn(coalesce_over_param(false));
        assert!(ir.contains("phi ptr "), "IR was:\n{ir}");
        assert!(!ir.contains("select i1"), "IR was:\n{ir}");
    }

    /// A narrower else arm is widened inside its own block, so the φ at the
    /// merge sees one width.
    #[test]
    fn test_ternary_widens_a_narrower_arm_before_the_merge() {
        let body = ternary(
            cond_param(),
            typed_int(HirType::I64, 1),
            typed_int(HirType::I32, 2),
            HirType::I64,
        );
        let ir = compile_fn(bool_param_fn(body, HirType::I64));
        assert!(ir.contains("phi i64 "), "IR was:\n{ir}");
    }

    /// A then arm that returns reaches no join, so the φ has no incoming from it.
    #[test]
    fn test_ternary_terminated_then_arm_contributes_no_phi_incoming() {
        let returning_then = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Block(Box::new(HirBlock::new(
                vec![HirStmt::new(
                    HirStmtKind::Return(Some(typed_int(HirType::I32, 1))),
                    Span::dummy(),
                )],
                Span::dummy(),
            ))),
        );
        let body = ternary(
            cond_param(),
            returning_then,
            typed_int(HirType::I32, 2),
            HirType::I32,
        );
        let ir = compile_fn(bool_param_fn(body, HirType::I32));
        assert!(!ir.contains("[ 1, %"), "IR was:\n{ir}");
    }

    /// A block with no tail value yields a zero of its own type, so the return
    /// that consumes it stays well-typed.
    #[test]
    fn test_block_expr_without_a_tail_yields_a_zero_of_its_type() {
        let empty = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Block(Box::new(HirBlock::new(vec![], Span::dummy()))),
        );
        let ir = compile_fn(wrap(empty, HirType::I32));
        assert!(ir.contains("ret i32 0"), "IR was:\n{ir}");
    }

    #[test]
    fn test_block_expr_tail_value_is_the_value_returned() {
        let tail = HirBlock::with_result(vec![], typed_int(HirType::I32, 7), Span::dummy());
        let block = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Block(Box::new(tail)),
        );
        let ir = compile_fn(wrap(block, HirType::I32));
        assert!(ir.contains("ret i32 7"), "IR was:\n{ir}");
    }
}
