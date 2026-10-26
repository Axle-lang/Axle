//! Short-circuit logical operators `&&` and `||`.
//!
//! Evaluates `lhs` in the current block, branches into a `rhs` block only on the
//! edge that needs the right operand, then φs the two bools in `merge`.

use axle_hir::{HirLogicBinary, LogicOp};

use axle_codegen_kernel::ir::Value;
use axle_codegen_kernel::regions::{CondGuard, CondGuardLabels, GuardedEdge};

use super::ProgramCodegen;
use crate::error::CodegenError;
use crate::labels;

/// Lowers `&&` / `||` with short-circuit evaluation to an `i1`.
pub(in crate::hir_codegen) fn logic<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    logic: &HirLogicBinary,
) -> Result<Value<'ctx>, CodegenError> {
    let (op, rhs) = (logic.op, &logic.rhs);
    let l = cg.lower_cond(&logic.lhs)?;

    // `&&`: a true lhs needs the rhs, a false one is the answer. `||`: a false
    // lhs needs the rhs, a true one is the answer.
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
    // A diverging rhs (`flag && { return }`) never reaches the merge and owes no
    // φ incoming; the region reads that from the builder.
    let r = cg.lower_cond(rhs)?;
    let bool_ty = cg.ir().bool_type().into();
    Ok(guard.seal(
        &cg.ir(),
        bool_ty,
        r.into(),
        shortcircuit.into(),
        labels::LL_LOGIC_PHI,
    )?)
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir::{
        HirBlock, HirExpr, HirExprKind, HirFunction, HirNodeId, HirProgram, HirStmt, HirStmtKind,
        HirType, LogicOp,
    };

    use axle_codegen_kernel::ir::Context;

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
        let ctx = Context::new();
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

    /// `&&` whose RHS DIVERGES (`flag && { return false; true }`) leaves the
    /// builder on a terminated block; a second `br` and a φ incoming from a
    /// predecessor that never reaches the merge would make `module.verify()`
    /// reject the function. The same case `null_coalesce` handles.
    #[test]
    fn logic_and_rhs_diverges_verifies() {
        let ctx = Context::new();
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
        let ctx = Context::new();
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
