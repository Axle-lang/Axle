//! Short-circuit logical operators `&&` and `||`.
//!
//! LLVM pattern — build three blocks (`rhs`, `merge`), evaluate
//! `lhs` in the current block, branch on the lhs bool, evaluate
//! `rhs` only on the branch that needs it, then phi the two
//! incoming bools in `merge`.

use super::HirCodegen;
use crate::labels;
use crate::error::CodegenError;
use axle_hir::{HirExpr, LogicOp};
use inkwell::values::{BasicValue, BasicValueEnum, PhiValue};

fn llvm_err(e: inkwell::builder::BuilderError) -> CodegenError {
    CodegenError::LlvmError {
        message: e.to_string(),
    }
}

pub(super) fn logic<'ctx>(
    cg: &mut HirCodegen<'ctx>,
    op: LogicOp,
    lhs: &HirExpr,
    rhs: &HirExpr,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let l = super::expr::lower(cg, lhs)?.into_int_value();

    let function = cg
        .builder
        .get_insert_block()
        .and_then(|b| b.get_parent())
        .ok_or_else(|| CodegenError::Internal {
            message: "no enclosing function at logic op".into(),
        })?;

    let rhs_block = cg.context.append_basic_block(function, labels::LL_LOGIC_RHS);
    let merge_block = cg.context.append_basic_block(function, labels::LL_LOGIC_MERGE);

    // Short-circuit rules:
    //   `&&` — if lhs is true, need to evaluate rhs; else skip to
    //          merge with `false`.
    //   `||` — if lhs is true, skip to merge with `true`; else
    //          evaluate rhs.
    let lhs_shortcircuit_value = match op {
        LogicOp::And => cg.context.bool_type().const_int(0, false),
        LogicOp::Or => cg.context.bool_type().const_int(1, false),
    };

    let lhs_block = cg.builder.get_insert_block().unwrap();
    match op {
        LogicOp::And => {
            cg.builder
                .build_conditional_branch(l, rhs_block, merge_block)
                .map_err(llvm_err)?;
        }
        LogicOp::Or => {
            cg.builder
                .build_conditional_branch(l, merge_block, rhs_block)
                .map_err(llvm_err)?;
        }
    }

    // Emit rhs evaluation.
    cg.builder.position_at_end(rhs_block);
    let r = super::expr::lower(cg, rhs)?.into_int_value();
    let rhs_exit = cg.builder.get_insert_block().unwrap();
    cg.builder
        .build_unconditional_branch(merge_block)
        .map_err(llvm_err)?;

    // Merge with phi.
    cg.builder.position_at_end(merge_block);
    let phi: PhiValue<'ctx> = cg
        .builder
        .build_phi(cg.context.bool_type(), labels::LL_LOGIC_PHI)
        .map_err(llvm_err)?;
    phi.add_incoming(&[
        (&lhs_shortcircuit_value as &dyn BasicValue<'ctx>, lhs_block),
        (&r as &dyn BasicValue<'ctx>, rhs_exit),
    ]);
    Ok(phi.as_basic_value())
}

#[cfg(test)]
mod tests {
    use super::super::compile_hir_to_module;
    use axle_common::Span;
    use axle_hir::{
        HirBlock, HirExpr, HirExprKind, HirFunction, HirNodeId, HirProgram, HirStmt,
        HirStmtKind, HirType, LogicOp,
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
            HirExprKind::LogicBinary {
                op: LogicOp::And,
                lhs: Box::new(bool_lit(true)),
                rhs: Box::new(bool_lit(false)),
            },
        );
        let ret = HirStmt::new(HirStmtKind::Return(Some(and)), Span::dummy());
        let f = HirFunction {
            id: axle_hir::FunctionId::new(0),
            name: "f".into(),
            params: vec![],
            return_type: HirType::Bool,
            body: HirBlock::new(vec![ret], Span::dummy()),
            throws: vec![],
            is_async: false,
            is_native: false,
            locals: vec![],
            span: Span::dummy(),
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
            HirExprKind::LogicBinary {
                op: LogicOp::Or,
                lhs: Box::new(bool_lit(false)),
                rhs: Box::new(bool_lit(true)),
            },
        );
        let ret = HirStmt::new(HirStmtKind::Return(Some(or)), Span::dummy());
        let f = HirFunction {
            id: axle_hir::FunctionId::new(0),
            name: "f".into(),
            params: vec![],
            return_type: HirType::Bool,
            body: HirBlock::new(vec![ret], Span::dummy()),
            throws: vec![],
            is_async: false,
            is_native: false,
            locals: vec![],
            span: Span::dummy(),
        };
        let mut hir = HirProgram::new();
        hir.push_function(f);
        let m = compile_hir_to_module(&hir, &ctx, "t").unwrap();
        m.verify().unwrap();
    }
}
