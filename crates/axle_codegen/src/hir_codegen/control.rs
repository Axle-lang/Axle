//! Control flow in expression position: `Ternary`, `If`, `Block`.
//!
//! All three produce a value and are lowered as basic-block
//! diamonds with a phi at the merge.

use super::HirCodegen;
use crate::labels;
use crate::error::CodegenError;
use axle_hir::{HirBlock, HirExpr, HirType};
use inkwell::values::{BasicValue, BasicValueEnum};

fn llvm_err(e: inkwell::builder::BuilderError) -> CodegenError {
    CodegenError::LlvmError {
        message: e.to_string(),
    }
}

pub(super) fn ternary<'ctx>(
    cg: &mut HirCodegen<'ctx>,
    cond: &HirExpr,
    then_expr: &HirExpr,
    else_expr: &HirExpr,
    result_ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    diamond(cg, cond, then_expr, else_expr, result_ty)
}

pub(super) fn if_expr<'ctx>(
    cg: &mut HirCodegen<'ctx>,
    cond: &HirExpr,
    then_expr: &HirExpr,
    else_expr: &HirExpr,
    result_ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    diamond(cg, cond, then_expr, else_expr, result_ty)
}

fn diamond<'ctx>(
    cg: &mut HirCodegen<'ctx>,
    cond: &HirExpr,
    then_expr: &HirExpr,
    else_expr: &HirExpr,
    result_ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let function = cg
        .builder
        .get_insert_block()
        .and_then(|b| b.get_parent())
        .ok_or_else(|| CodegenError::Internal {
            message: "no enclosing function for if-expr".into(),
        })?;
    let c = super::expr::lower(cg, cond)?.into_int_value();
    let then_bb = cg.context.append_basic_block(function, labels::LL_IFX_THEN);
    let else_bb = cg.context.append_basic_block(function, labels::LL_IFX_ELSE);
    let merge_bb = cg.context.append_basic_block(function, labels::LL_IFX_MERGE);

    cg.builder
        .build_conditional_branch(c, then_bb, else_bb)
        .map_err(llvm_err)?;

    cg.builder.position_at_end(then_bb);
    let t_val = super::expr::lower(cg, then_expr)?;
    let t_exit = cg.builder.get_insert_block().unwrap();
    cg.builder
        .build_unconditional_branch(merge_bb)
        .map_err(llvm_err)?;

    cg.builder.position_at_end(else_bb);
    let e_val = super::expr::lower(cg, else_expr)?;
    let e_exit = cg.builder.get_insert_block().unwrap();
    cg.builder
        .build_unconditional_branch(merge_bb)
        .map_err(llvm_err)?;

    cg.builder.position_at_end(merge_bb);
    let ty = cg.type_mapper.map(result_ty)?;
    let phi = cg
        .builder
        .build_phi(ty, labels::LL_IFX_PHI)
        .map_err(llvm_err)?;
    phi.add_incoming(&[
        (&t_val as &dyn BasicValue<'ctx>, t_exit),
        (&e_val as &dyn BasicValue<'ctx>, e_exit),
    ]);
    Ok(phi.as_basic_value())
}

/// `Block(HirBlock)` as an expression — walks the stmts, evaluates
/// the trailing `result`, returns it. A block without a trailing
/// expression evaluates to `Unit` (`i8 0`).
pub(super) fn block_expr<'ctx>(
    cg: &mut HirCodegen<'ctx>,
    block: &HirBlock,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    super::stmt::lower_block(cg, block)?;
    match &block.result {
        Some(r) => super::expr::lower(cg, r),
        None => Ok(cg.context.i8_type().const_zero().into()),
    }
}

#[cfg(test)]
mod tests {
    use super::super::compile_hir_to_module;
    use axle_common::Span;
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
        }
    }

    #[test]
    fn ternary_returns_phi() {
        let t = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Ternary {
                cond: Box::new(bool_lit(true)),
                then_expr: Box::new(int(1)),
                else_expr: Box::new(int(2)),
            },
        );
        let mut hir = HirProgram::new();
        hir.push_function(wrap(t, HirType::I32));
        let ctx = Context::create();
        compile_hir_to_module(&hir, &ctx, "t").unwrap().verify().unwrap();
    }

    #[test]
    fn if_as_expression_returns_phi() {
        let i = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::If {
                cond: Box::new(bool_lit(false)),
                then_expr: Box::new(int(10)),
                else_expr: Box::new(int(20)),
            },
        );
        let mut hir = HirProgram::new();
        hir.push_function(wrap(i, HirType::I32));
        let ctx = Context::create();
        compile_hir_to_module(&hir, &ctx, "t").unwrap().verify().unwrap();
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
        compile_hir_to_module(&hir, &ctx, "t").unwrap().verify().unwrap();
    }
}
