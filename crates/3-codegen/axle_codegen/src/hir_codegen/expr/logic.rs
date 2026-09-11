//! Short-circuit logical operators `&&` and `||`.
//!
//! LLVM pattern — build three blocks (`rhs`, `merge`), evaluate
//! `lhs` in the current block, branch on the lhs bool, evaluate
//! `rhs` only on the branch that needs it, then phi the two
//! incoming bools in `merge`.

use inkwell::values::BasicValueEnum;

use axle_codegen_kernel::regions::{CondGuard, CondGuardLabels, GuardedEdge};
use axle_hir::{HirExpr, LogicOp};

use super::ProgramCodegen;
use crate::error::CodegenError;
use crate::labels;

pub(in crate::hir_codegen) fn logic<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    op: LogicOp,
    lhs: &HirExpr,
    rhs: &HirExpr,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let l = cg.lower_cond(lhs)?;

    // Short-circuit rules:
    //   `&&` — a true lhs needs the rhs; a false one is already the answer.
    //   `||` — a false lhs needs the rhs; a true one is already the answer.
    let (edge, shortcircuit) = match op {
        LogicOp::And => (GuardedEdge::WhenTrue, cg.const_bool(false)),
        LogicOp::Or => (GuardedEdge::WhenFalse, cg.const_bool(true)),
    };

    let guard = CondGuard::open(
        &cg.ir(),
        l,
        edge,
        CondGuardLabels {
            work: labels::LL_LOGIC_RHS,
            join: labels::LL_LOGIC_MERGE,
        },
    )?;
    // The rhs may itself diverge (`flag && { return }` / `x || throw`), in
    // which case it never reaches the merge and owes no φ incoming. The region
    // reads that from the builder; the value below is simply dropped with it.
    let r = cg.lower_int(rhs)?;
    let bool_ty = cg.ir().bool_type().into();
    Ok(guard.seal(
        &cg.ir(),
        bool_ty,
        r.into(),
        BasicValueEnum::from(shortcircuit.as_int()),
        labels::LL_LOGIC_PHI,
    )?)
}

#[cfg(test)]
mod tests {
    use inkwell::context::Context;

    use axle_diagnostics::Span;
    use axle_hir::{
        HirBlock, HirExpr, HirExprKind, HirFunction, HirNodeId, HirProgram, HirStmt, HirStmtKind,
        HirType, LogicOp,
    };

    use crate::hir_codegen::expr::compile_hir_to_module;

    fn bool_lit(b: bool) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Bool,
            HirExprKind::BoolLiteral(b),
        )
    }

    #[test]
    fn logic_and_compiles_with_phi() {
        let ctx = Context::create();
        let and = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Bool,
            HirExprKind::LogicBinary(axle_hir::HirLogicBinary {
                op: LogicOp::And,
                lhs: Box::new(bool_lit(true)),
                rhs: Box::new(bool_lit(false)),
            }),
        );
        let ret = HirStmt::new(HirStmtKind::Return(Some(and)), Span::dummy());
        let f = HirFunction {
            name: "f".into(),
            return_type: HirType::Bool,
            body: HirBlock::new(vec![ret], Span::dummy()),
            ..Default::default()
        };
        let mut hir = HirProgram::new();
        hir.push_function(f);
        let m = compile_hir_to_module(&hir, &ctx, "t").unwrap();
        m.verify().unwrap();
    }

    /// `&&` whose RHS operand DIVERGES (`flag && { return false; true }` —
    /// a block-expr terminated by `return` before its tail). The RHS block
    /// terminates, so lowering it leaves the builder on a terminated block:
    /// without an early-terminator guard, `logic` would append a second `br`
    /// and add a φ incoming from a predecessor that never reaches the merge →
    /// `module.verify()` rejects the function. Mirror of the guard
    /// `expr/control.rs::null_coalesce` already has.
    #[test]
    fn logic_and_rhs_diverges_verifies() {
        let ctx = Context::create();
        let diverging = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Bool,
            HirExprKind::Block(Box::new(HirBlock::with_result(
                vec![HirStmt::new(
                    HirStmtKind::Return(Some(bool_lit(false))),
                    Span::dummy(),
                )],
                bool_lit(true),
                Span::dummy(),
            ))),
        );
        let and = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Bool,
            HirExprKind::LogicBinary(axle_hir::HirLogicBinary {
                op: LogicOp::And,
                lhs: Box::new(bool_lit(true)),
                rhs: Box::new(diverging),
            }),
        );
        let ret = HirStmt::new(HirStmtKind::Return(Some(and)), Span::dummy());
        let f = HirFunction {
            name: "f".into(),
            return_type: HirType::Bool,
            body: HirBlock::new(vec![ret], Span::dummy()),
            ..Default::default()
        };
        let mut hir = HirProgram::new();
        hir.push_function(f);
        let m = compile_hir_to_module(&hir, &ctx, "t").unwrap();
        m.verify().unwrap();
    }

    #[test]
    fn logic_or_compiles_with_phi() {
        let ctx = Context::create();
        let or = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Bool,
            HirExprKind::LogicBinary(axle_hir::HirLogicBinary {
                op: LogicOp::Or,
                lhs: Box::new(bool_lit(false)),
                rhs: Box::new(bool_lit(true)),
            }),
        );
        let ret = HirStmt::new(HirStmtKind::Return(Some(or)), Span::dummy());
        let f = HirFunction {
            name: "f".into(),
            return_type: HirType::Bool,
            body: HirBlock::new(vec![ret], Span::dummy()),
            ..Default::default()
        };
        let mut hir = HirProgram::new();
        hir.push_function(f);
        let m = compile_hir_to_module(&hir, &ctx, "t").unwrap();
        m.verify().unwrap();
    }
}
