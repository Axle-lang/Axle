//! HIR operator lowering — arith, cmp, bit, unary.
//!
//! Logic (`&&` / `||`) lives in a separate module because it
//! needs basic-block branching for short-circuit semantics.
//! Range produces a runtime value and is punted until the stdlib
//! wrappers land.

use super::HirCodegen;
use crate::error::CodegenError;
use axle_hir::{ArithOp, BitOp, CmpOp, HirExpr, HirType, UnaryOp};
use inkwell::values::{BasicValueEnum, FloatValue, IntValue};
use inkwell::{FloatPredicate, IntPredicate};

fn llvm_err(e: inkwell::builder::BuilderError) -> CodegenError {
    CodegenError::LlvmError {
        message: e.to_string(),
    }
}

/// Lower an arithmetic binary op. Dispatches on whether both
/// operands are floats; integer ops use signed semantics.
pub(super) fn arith<'ctx>(
    cg: &mut HirCodegen<'ctx>,
    op: ArithOp,
    lhs: &HirExpr,
    rhs: &HirExpr,
    result_ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let l = super::expr::lower(cg, lhs)?;
    let r = super::expr::lower(cg, rhs)?;
    if is_float(result_ty) {
        let lf = l.into_float_value();
        let rf = r.into_float_value();
        Ok(arith_float(cg, op, lf, rf)?.into())
    } else {
        let li = l.into_int_value();
        let ri = r.into_int_value();
        Ok(arith_int(cg, op, li, ri)?.into())
    }
}

fn arith_int<'ctx>(
    cg: &HirCodegen<'ctx>,
    op: ArithOp,
    l: IntValue<'ctx>,
    r: IntValue<'ctx>,
) -> Result<IntValue<'ctx>, CodegenError> {
    let b = &cg.builder;
    Ok(match op {
        ArithOp::Add => b.build_int_add(l, r, "add").map_err(llvm_err)?,
        ArithOp::Sub => b.build_int_sub(l, r, "sub").map_err(llvm_err)?,
        ArithOp::Mul => b.build_int_mul(l, r, "mul").map_err(llvm_err)?,
        ArithOp::Div => b.build_int_signed_div(l, r, "sdiv").map_err(llvm_err)?,
        ArithOp::Mod => b.build_int_signed_rem(l, r, "srem").map_err(llvm_err)?,
    })
}

fn arith_float<'ctx>(
    cg: &HirCodegen<'ctx>,
    op: ArithOp,
    l: FloatValue<'ctx>,
    r: FloatValue<'ctx>,
) -> Result<FloatValue<'ctx>, CodegenError> {
    let b = &cg.builder;
    Ok(match op {
        ArithOp::Add => b.build_float_add(l, r, "fadd").map_err(llvm_err)?,
        ArithOp::Sub => b.build_float_sub(l, r, "fsub").map_err(llvm_err)?,
        ArithOp::Mul => b.build_float_mul(l, r, "fmul").map_err(llvm_err)?,
        ArithOp::Div => b.build_float_div(l, r, "fdiv").map_err(llvm_err)?,
        ArithOp::Mod => b.build_float_rem(l, r, "frem").map_err(llvm_err)?,
    })
}

/// Lower a comparison. Always yields an `i1` (bool).
pub(super) fn cmp<'ctx>(
    cg: &mut HirCodegen<'ctx>,
    op: CmpOp,
    lhs: &HirExpr,
    rhs: &HirExpr,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let l = super::expr::lower(cg, lhs)?;
    let r = super::expr::lower(cg, rhs)?;
    // Use the operand type to pick int vs float comparison.
    if is_float(&lhs.ty) {
        let pred = match op {
            CmpOp::Eq => FloatPredicate::OEQ,
            CmpOp::NotEq => FloatPredicate::ONE,
            CmpOp::Less => FloatPredicate::OLT,
            CmpOp::LessEq => FloatPredicate::OLE,
            CmpOp::Greater => FloatPredicate::OGT,
            CmpOp::GreaterEq => FloatPredicate::OGE,
        };
        Ok(cg
            .builder
            .build_float_compare(
                pred,
                l.into_float_value(),
                r.into_float_value(),
                "fcmp",
            )
            .map_err(llvm_err)?
            .into())
    } else {
        let pred = match op {
            CmpOp::Eq => IntPredicate::EQ,
            CmpOp::NotEq => IntPredicate::NE,
            CmpOp::Less => IntPredicate::SLT,
            CmpOp::LessEq => IntPredicate::SLE,
            CmpOp::Greater => IntPredicate::SGT,
            CmpOp::GreaterEq => IntPredicate::SGE,
        };
        Ok(cg
            .builder
            .build_int_compare(pred, l.into_int_value(), r.into_int_value(), "icmp")
            .map_err(llvm_err)?
            .into())
    }
}

/// Lower a bitwise op. Shifts use arithmetic (signed) right.
pub(super) fn bit<'ctx>(
    cg: &mut HirCodegen<'ctx>,
    op: BitOp,
    lhs: &HirExpr,
    rhs: &HirExpr,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let l = super::expr::lower(cg, lhs)?.into_int_value();
    let r = super::expr::lower(cg, rhs)?.into_int_value();
    let b = &cg.builder;
    Ok(match op {
        BitOp::And => b.build_and(l, r, "and").map_err(llvm_err)?.into(),
        BitOp::Or => b.build_or(l, r, "or").map_err(llvm_err)?.into(),
        BitOp::Xor => b.build_xor(l, r, "xor").map_err(llvm_err)?.into(),
        BitOp::Shl => b.build_left_shift(l, r, "shl").map_err(llvm_err)?.into(),
        BitOp::Shr => b.build_right_shift(l, r, true, "ashr").map_err(llvm_err)?.into(),
    })
}

pub(super) fn unary<'ctx>(
    cg: &mut HirCodegen<'ctx>,
    op: UnaryOp,
    operand: &HirExpr,
    result_ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let v = super::expr::lower(cg, operand)?;
    let b = &cg.builder;
    Ok(match op {
        UnaryOp::Neg => {
            if is_float(result_ty) {
                b.build_float_neg(v.into_float_value(), "fneg")
                    .map_err(llvm_err)?
                    .into()
            } else {
                b.build_int_neg(v.into_int_value(), "neg")
                    .map_err(llvm_err)?
                    .into()
            }
        }
        UnaryOp::LogicalNot => b
            .build_not(v.into_int_value(), "lnot")
            .map_err(llvm_err)?
            .into(),
        UnaryOp::BitNot => b
            .build_not(v.into_int_value(), "bnot")
            .map_err(llvm_err)?
            .into(),
    })
}

fn is_float(ty: &HirType) -> bool {
    matches!(ty, HirType::F32 | HirType::F64)
}

#[cfg(test)]
mod tests {
    use super::super::compile_hir_to_module;
    use axle_common::Span;
    use axle_hir::{
        ArithOp, CmpOp, HirBlock, HirExpr, HirExprKind, HirFunction, HirNodeId, HirProgram,
        HirStmt, HirStmtKind, HirType,
    };
    use inkwell::context::Context;

    fn int_lit(v: i64) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(v),
        )
    }

    fn fn_with(name: &str, ret: HirType, stmts: Vec<HirStmt>) -> HirFunction {
        HirFunction {
            id: axle_hir::FunctionId::new(0),
            name: name.into(),
            params: vec![],
            return_type: ret,
            body: HirBlock::new(stmts, Span::dummy()),
            throws: vec![],
            is_async: false,
            is_native: false,
            locals: vec![],
            span: Span::dummy(),
        }
    }

    #[test]
    fn arith_add_compiles() {
        let ctx = Context::create();
        let add = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::ArithBinary {
                op: ArithOp::Add,
                lhs: Box::new(int_lit(2)),
                rhs: Box::new(int_lit(3)),
            },
        );
        let ret = HirStmt::new(HirStmtKind::Return(Some(add)), Span::dummy());
        let mut hir = HirProgram::new();
        hir.push_function(fn_with("f", HirType::I32, vec![ret]));
        let m = compile_hir_to_module(&hir, &ctx, "t").unwrap();
        m.verify().unwrap();
    }

    #[test]
    fn cmp_less_than_compiles() {
        let ctx = Context::create();
        let cmp = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Bool,
            HirExprKind::CmpBinary {
                op: CmpOp::Less,
                lhs: Box::new(int_lit(1)),
                rhs: Box::new(int_lit(2)),
            },
        );
        let ret = HirStmt::new(HirStmtKind::Return(Some(cmp)), Span::dummy());
        let mut hir = HirProgram::new();
        hir.push_function(fn_with("f", HirType::Bool, vec![ret]));
        let m = compile_hir_to_module(&hir, &ctx, "t").unwrap();
        m.verify().unwrap();
    }

    #[test]
    fn bit_xor_compiles() {
        let ctx = Context::create();
        let xor = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::BitBinary {
                op: axle_hir::BitOp::Xor,
                lhs: Box::new(int_lit(0xff)),
                rhs: Box::new(int_lit(0x0f)),
            },
        );
        let ret = HirStmt::new(HirStmtKind::Return(Some(xor)), Span::dummy());
        let mut hir = HirProgram::new();
        hir.push_function(fn_with("f", HirType::I32, vec![ret]));
        let m = compile_hir_to_module(&hir, &ctx, "t").unwrap();
        m.verify().unwrap();
    }

    #[test]
    fn unary_neg_compiles() {
        let ctx = Context::create();
        let neg = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Unary {
                op: axle_hir::UnaryOp::Neg,
                operand: Box::new(int_lit(5)),
            },
        );
        let ret = HirStmt::new(HirStmtKind::Return(Some(neg)), Span::dummy());
        let mut hir = HirProgram::new();
        hir.push_function(fn_with("f", HirType::I32, vec![ret]));
        let m = compile_hir_to_module(&hir, &ctx, "t").unwrap();
        m.verify().unwrap();
    }
}
