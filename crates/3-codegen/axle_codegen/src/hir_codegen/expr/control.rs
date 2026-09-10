//! Control flow in expression position: `Ternary`, `If`, `Block`.
//!
//! All three produce a value and are lowered as basic-block
//! diamonds with a phi at the merge.

use inkwell::values::BasicValueEnum;

use axle_codegen_kernel::regions::{
    CondBranch, CondBranchLabels, CondGuard, CondGuardLabels, GuardedEdge,
};
use axle_hir::{HirBlock, HirExpr, HirNullCoalesce, HirType};

use super::numeric;
use super::{dispatch_stmt, ProgramCodegen};
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::nullable::{self, NullTest};
use crate::hir_codegen::optimization::metadata::branch_weights::{self, BranchProfile};
use crate::labels;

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
    let rhs_val = numeric::coerce_numeric(cg, rhs_val, result_ty)?;
    let (present, live_lhs) = nullable::test_and_value(cg, &lhs.ty, lhs_val, NullTest::Present)?;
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
    // Evaluate the (possibly nullable) lhs once, then reduce it to the
    // test and the value that flows on the non-null edge.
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

    // The fallback may itself early-terminate (a block-expr ending in
    // `return` / `throw` / `break`), in which case it never reaches the merge
    // and owes no φ incoming — the region reads that from the builder.
    let rhs_val = cg.lower_expr(rhs)?;
    // Sema accepts a narrower fallback (`i64_null ?? -1`, the `-1` an i32) by
    // widening it to the result type; the φ needs both incomings at the exact
    // result width. A no-op for pointer-shaped results.
    let rhs_val = numeric::coerce_numeric(cg, rhs_val, result_ty)?;

    let ty = cg.mcg.type_mapper.map(result_ty)?;
    Ok(guard.seal(&cg.ir(), ty, rhs_val, live_lhs, labels::LL_IFX_PHI)?)
}

/// `cond ? then : else` and the `if`-expression — a two-way region joined by
/// a φ.
///
/// The blocks and the branch are [`CondBranch`]'s; what stays here is the
/// pair of facts the kernel has no view on: each arm's value has to reach the
/// φ at the diamond's own result type, and two live arms disagreeing on that
/// type is a sema bug worth a diagnostic naming both.
pub(in crate::hir_codegen) fn lower_diamond<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    cond: &HirExpr,
    then_expr: &HirExpr,
    else_expr: &HirExpr,
    result_ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let c = cg.lower_cond(cond)?;
    let region = CondBranch::open(
        &cg.ir(),
        c,
        CondBranchLabels {
            then: labels::LL_IFX_THEN,
            els: labels::LL_IFX_ELSE,
            join: labels::LL_IFX_MERGE,
        },
    )?;

    let then_val = lower_arm(cg, then_expr, result_ty)?;
    let region = region.otherwise(&cg.ir(), then_val)?;
    let else_val = lower_arm(cg, else_expr, result_ty)?;

    refuse_arm_type_mismatch(then_val, else_val)?;
    let ty = cg.mcg.type_mapper.map(result_ty)?;
    Ok(region.seal(&cg.ir(), ty, else_val, labels::LL_IFX_PHI)?)
}

/// Lower one arm at the builder's current position and bring its value to the
/// diamond's result type. `None` when the arm terminated on its own — an
/// inner `return`, `throw` or `break` reaches no join and contributes no
/// incoming.
///
/// Two coercions, both emitted inside the arm's own block. Sema's
/// `TernaryBranch` assignability accepts an arm narrower than the result
/// (`c ? aI64 : bI32` stamps the ternary `i64` off the then-arm and leaves the
/// else-arm `i32`) without wrapping it in a `Cast`, so the width is matched
/// here — the same reason `match_expr` and `null_coalesce` coerce their arms.
/// And when the result is a tagged `Nullable<value-primitive>`, a bare scalar
/// arm or a `null` literal has to be lifted into the `{ i1, T }` struct, or it
/// would disagree with the φ's own type.
fn lower_arm<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    expr: &HirExpr,
    result_ty: &HirType,
) -> Result<Option<BasicValueEnum<'ctx>>, CodegenError> {
    let val = cg.lower_expr(expr)?;
    if cg.current_block_is_terminated() {
        return Ok(None);
    }

    let val = numeric::coerce_numeric(cg, val, result_ty)?;
    let val = nullable::coerce_nullable_boundary(cg, result_ty, val)?;
    Ok(Some(val))
}

/// Two live arms must reach the φ at one type.
///
/// The kernel refuses the mismatch too, but from a position that can only
/// name the φ; this one renders both LLVM types, which is what says *which*
/// arm drifted. An arm that terminated contributes no incoming and so cannot
/// disagree with anything.
fn refuse_arm_type_mismatch(
    then_val: Option<BasicValueEnum<'_>>,
    else_val: Option<BasicValueEnum<'_>>,
) -> Result<(), CodegenError> {
    if let (Some(t), Some(e)) = (then_val, else_val) {
        if t.get_type() != e.get_type() {
            return Err(internal_err(msg::diamond_type_mismatch(
                t.get_type(),
                e.get_type(),
            )));
        }
    }
    Ok(())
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
    result_ty: &axle_hir::HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    for stmt in &block.stmts {
        dispatch_stmt::lower(cg, stmt)?;
        if cg.current_block_is_terminated() {
            // Early terminator (inner `return` / `throw` / `break`): the merge
            // value is unreachable, and the caller still needs *something* to
            // put in its φ or its slot.
            //
            // A zero of the block's **own** type, not of `Unit`. Nothing reads
            // it either way, but a `Unit` here is an `i8` handed to a caller
            // holding an `i32` slot — a dead store of the wrong width, which
            // is indistinguishable from a live one that is wrong. Typing the
            // dead value keeps the only difference the one that matters:
            // whether the path runs.
            let llvm_ty = cg.mcg.type_mapper.map(result_ty)?;
            return Ok(cg.zero_of(llvm_ty));
        }
    }
    match &block.result {
        Some(r) => cg.lower_expr(r),
        // No trailing expression. For a `Unit` block that is the whole story;
        // for a block typed otherwise it means every path out of it diverged,
        // so the value is unreachable — and it is typed for the same reason
        // the early-terminator arm above types its own: an untyped dead store
        // reads exactly like a live one that is wrong.
        None => {
            let llvm_ty = cg.mcg.type_mapper.map(result_ty)?;
            Ok(cg.zero_of(llvm_ty))
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_hir::StringId;

    use crate::hir_codegen::expr::compile_hir_to_module;
    use axle_diagnostics::Span;
    use axle_hir::{
        HirBlock, HirExpr, HirExprKind, HirFunction, HirNodeId, HirProgram, HirStmt, HirStmtKind,
        HirType,
    };
    use inkwell::context::Context;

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
