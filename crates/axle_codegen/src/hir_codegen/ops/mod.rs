//! HIR operator lowering — arith, cmp, bit, unary.
//!
//! Logic (`&&` / `||`) lives in a separate module because it
//! needs basic-block branching for short-circuit semantics.
//! Range produces a runtime value and is punted until the stdlib
//! wrappers land.

use super::numeric::{coerce_numeric, is_float, promote_pair};
use super::ProgramCodegen;
use crate::error::CodegenError;
use crate::labels;
use axle_hir::{ArithOp, BitOp, CmpOp, HirExpr, HirType, UnaryOp};
use inkwell::values::{BasicValueEnum, FloatValue, IntValue};
use inkwell::{FloatPredicate, IntPredicate};

/// Lower an arithmetic binary op. Dispatches on whether both
/// operands are floats; integer ops use signed semantics.
///
/// Each operand is coerced to `result_ty` before the op so mixed-
/// width pairs like `1_i32 + 2_i64` (where sema widens the HIR node
/// to `I64` but the LHS lowers as `i32`) don't feed mismatched
/// widths to `build_int_add`.
pub(super) fn arith<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    op: ArithOp,
    lhs: &HirExpr,
    rhs: &HirExpr,
    result_ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let l = cg.lower_expr(lhs)?;
    let r = cg.lower_expr(rhs)?;
    let l = coerce_numeric(cg, l, result_ty)?;
    let r = coerce_numeric(cg, r, result_ty)?;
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

fn arith_int<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    op: ArithOp,
    l: IntValue<'ctx>,
    r: IntValue<'ctx>,
) -> Result<IntValue<'ctx>, CodegenError> {
    let b = &cg.mcg.builder;
    Ok(match op {
        ArithOp::Add => b.build_int_add(l, r, labels::LL_ADD)?,
        ArithOp::Sub => b.build_int_sub(l, r, labels::LL_SUB)?,
        ArithOp::Mul => b.build_int_mul(l, r, labels::LL_MUL)?,
        ArithOp::Div => b.build_int_signed_div(l, r, labels::LL_SDIV)?,
        ArithOp::Mod => b.build_int_signed_rem(l, r, labels::LL_SREM)?,
    })
}

fn arith_float<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    op: ArithOp,
    l: FloatValue<'ctx>,
    r: FloatValue<'ctx>,
) -> Result<FloatValue<'ctx>, CodegenError> {
    let b = &cg.mcg.builder;
    Ok(match op {
        ArithOp::Add => b.build_float_add(l, r, labels::LL_FADD)?,
        ArithOp::Sub => b.build_float_sub(l, r, labels::LL_FSUB)?,
        ArithOp::Mul => b.build_float_mul(l, r, labels::LL_FMUL)?,
        ArithOp::Div => b.build_float_div(l, r, labels::LL_FDIV)?,
        ArithOp::Mod => b.build_float_rem(l, r, labels::LL_FREM)?,
    })
}

/// Lower a comparison. Always yields an `i1` (bool).
///
/// Both operands are promoted to a common numeric type through
/// `numeric::coerce_numeric` before dispatch, mirroring `arith` —
/// mixed pairs like `x == 1.5` (where `x: i32`) would otherwise
/// feed mismatched value kinds to inkwell.
pub(super) fn cmp<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    op: CmpOp,
    lhs: &HirExpr,
    rhs: &HirExpr,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let l_raw = cg.lower_expr(lhs)?;
    let r_raw = cg.lower_expr(rhs)?;
    let common_ty = promote_pair(&lhs.ty, &rhs.ty).unwrap_or_else(|| lhs.ty.clone());
    let l = coerce_numeric(cg, l_raw, &common_ty)?;
    let r = coerce_numeric(cg, r_raw, &common_ty)?;
    if is_float(&common_ty) {
        let pred = match op {
            CmpOp::Eq => FloatPredicate::OEQ,
            CmpOp::NotEq => FloatPredicate::ONE,
            CmpOp::Less => FloatPredicate::OLT,
            CmpOp::LessEq => FloatPredicate::OLE,
            CmpOp::Greater => FloatPredicate::OGT,
            CmpOp::GreaterEq => FloatPredicate::OGE,
        };
        Ok(cg
            .mcg
            .builder
            .build_float_compare(
                pred,
                l.into_float_value(),
                r.into_float_value(),
                labels::LL_FCMP,
            )?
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
            .mcg
            .builder
            .build_int_compare(
                pred,
                l.into_int_value(),
                r.into_int_value(),
                labels::LL_ICMP,
            )?
            .into())
    }
}

/// Lower a bitwise op. Shifts use arithmetic (signed) right.
pub(super) fn bit<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    op: BitOp,
    lhs: &HirExpr,
    rhs: &HirExpr,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let l = cg.lower_expr(lhs)?.into_int_value();
    let r = cg.lower_expr(rhs)?.into_int_value();
    let b = &cg.mcg.builder;
    Ok(match op {
        BitOp::And => b.build_and(l, r, labels::LL_AND)?.into(),
        BitOp::Or => b.build_or(l, r, labels::LL_OR)?.into(),
        BitOp::Xor => b.build_xor(l, r, labels::LL_XOR)?.into(),
        BitOp::Shl => b.build_left_shift(l, r, labels::LL_SHL)?.into(),
        BitOp::Shr => b.build_right_shift(l, r, true, labels::LL_ASHR)?.into(),
    })
}

pub(super) fn unary<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    op: UnaryOp,
    operand: &HirExpr,
    result_ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let v = cg.lower_expr(operand)?;
    let b = &cg.mcg.builder;
    Ok(match op {
        UnaryOp::Neg => {
            if is_float(result_ty) {
                b.build_float_neg(v.into_float_value(), labels::LL_FNEG)?
                    .into()
            } else {
                b.build_int_neg(v.into_int_value(), labels::LL_NEG)?.into()
            }
        }
        UnaryOp::LogicalNot => b.build_not(v.into_int_value(), labels::LL_LNOT)?.into(),
        UnaryOp::BitNot => b.build_not(v.into_int_value(), labels::LL_BNOT)?.into(),
    })
}

#[cfg(test)]
mod tests;
