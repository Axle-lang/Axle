//! Short-circuit logical operators `&&` and `||`.
//!
//! LLVM pattern — build three blocks (`rhs`, `merge`), evaluate
//! `lhs` in the current block, branch on the lhs bool, evaluate
//! `rhs` only on the branch that needs it, then phi the two
//! incoming bools in `merge`.

use super::ProgramCodegen;
use crate::error::{internal_err, msg, CodegenError};
use crate::labels;
use axle_hir::{HirExpr, LogicOp};
use inkwell::values::{BasicValue, BasicValueEnum, PhiValue};

pub(in crate::hir_codegen) fn logic<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    op: LogicOp,
    lhs: &HirExpr,
    rhs: &HirExpr,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let l = cg.lower_int(lhs)?;

    let function = cg
        .ir()
        .insert_block()
        .and_then(|b| b.get_parent())
        .ok_or_else(|| internal_err(msg::NO_ENCLOSING_FUNCTION))?;

    let rhs_block = cg.ir().append_in(function, labels::LL_LOGIC_RHS);
    let merge_block = cg.ir().append_in(function, labels::LL_LOGIC_MERGE);

    // Short-circuit rules:
    //   `&&` — if lhs is true, need to evaluate rhs; else skip to
    //          merge with `false`.
    //   `||` — if lhs is true, skip to merge with `true`; else
    //          evaluate rhs.
    let lhs_shortcircuit_value = match op {
        LogicOp::And => cg.const_bool(false),
        LogicOp::Or => cg.const_bool(true),
    };

    let lhs_block = cg
        .ir()
        .insert_block()
        .ok_or_else(|| internal_err(msg::NO_ENCLOSING_FUNCTION))?;
    match op {
        LogicOp::And => {
            cg.ir().cond_br(l, rhs_block, merge_block)?;
        }
        LogicOp::Or => {
            cg.ir().cond_br(l, merge_block, rhs_block)?;
        }
    }

    // Emit rhs evaluation.
    cg.ir().position(rhs_block);
    let r = cg.lower_int(rhs)?;
    // The rhs operand may itself diverge (`flag && { return }` / `x || throw`):
    // a block-expr ending in `return` / `throw` / `break` terminates
    // `rhs_block` and never reaches the merge. Capture its exit block, then
    // bridge to the merge only when still live — and add the φ incoming only
    // for a live edge, or the φ's predecessor set disagrees with the CFG and
    // `module.verify()` rejects the function. Mirror of the guard
    // `expr/control.rs::null_coalesce` carries for the same shape.
    let rhs_exit = cg.ir().insert_block();
    let rhs_live = cg.branch_if_live(merge_block)?;

    // Merge with phi.
    cg.ir().position(merge_block);
    let phi: PhiValue<'ctx> = cg
        .ir()
        .phi_node(cg.context.bool_type(), labels::LL_LOGIC_PHI)?;
    // The lhs short-circuit edge always reaches the merge (the `cond_br`
    // false/true target); the rhs edge is added only when it actually flowed
    // into the merge.
    match (rhs_live, rhs_exit) {
        (true, Some(exit)) => {
            phi.add_incoming(&[
                (&lhs_shortcircuit_value as &dyn BasicValue<'ctx>, lhs_block),
                (&r as &dyn BasicValue<'ctx>, exit),
            ]);
        }
        _ => {
            phi.add_incoming(&[(&lhs_shortcircuit_value as &dyn BasicValue<'ctx>, lhs_block)]);
        }
    }
    Ok(phi.as_basic_value())
}

#[cfg(test)]
mod tests {
    use crate::hir_codegen::expr::compile_hir_to_module;
    use axle_diagnostics::Span;
    use axle_hir::{
        HirBlock, HirExpr, HirExprKind, HirFunction, HirNodeId, HirProgram, HirStmt, HirStmtKind,
        HirType, LogicOp,
    };
    use inkwell::context::Context;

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
