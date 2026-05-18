//! HIR operator lowering — arith, cmp, bit, unary.
//!
//! Logic (`&&` / `||`) lives in a separate module because it
//! needs basic-block branching for short-circuit semantics.
//! Range produces a runtime value and is punted until the stdlib
//! wrappers land.
//!
//! Internal split:
//! - [`arith`]: arithmetic ops (+, -, *, /, %) — integer / float
//!   dispatch, per-block CSE cache, signed-div / -rem UB guard.
//! - [`cmp`]: comparisons (numeric + pointer-pair shortcut).
//! - this file: bitwise + unary ops (small, no auxiliary state).

mod arith;
mod cmp;

pub(in crate::hir_codegen) use arith::arith;
pub(in crate::hir_codegen) use cmp::cmp;

use super::ProgramCodegen;
use crate::error::CodegenError;
use crate::labels;
use axle_hir::{BitOp, HirExpr, HirType, UnaryOp};
use inkwell::values::BasicValueEnum;
use inkwell::IntPredicate;

use super::numeric::is_float;

/// Lower a bitwise op. Shifts use arithmetic (signed) right.
pub(in crate::hir_codegen) fn bit<'ctx, 'hir>(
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

pub(in crate::hir_codegen) fn unary<'ctx, 'hir>(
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
                let fneg = b.build_float_neg(v.into_float_value(), labels::LL_FNEG)?;
                super::optimization::fast_math::apply_to_float(
                    fneg,
                    cg.state.bindings.current_fp_mode,
                );
                fneg.into()
            } else {
                b.build_int_neg(v.into_int_value(), labels::LL_NEG)?.into()
            }
        }
        UnaryOp::LogicalNot => {
            // `!bool[i]` peephole: when the operand is the result of
            // a `trunc i8 → i1` (typical of indexing a `boolean[N]`
            // array), emit `icmp eq i8 V, 0` directly and skip the
            // intermediate `xor i1 …, true`. Same shape LLVM
            // instcombine reaches at -O1+.
            let int_v = v.into_int_value();
            if int_v.get_type().get_bit_width() == 1 {
                if let Some(inst) = int_v.as_instruction() {
                    use inkwell::values::InstructionOpcode;
                    if inst.get_opcode() == InstructionOpcode::Trunc {
                        if let Some(operand) = inst.get_operand(0) {
                            if let Some(src_basic) =
                                super::ctx::llvm_helpers::operand_value(operand)
                            {
                                let src_int = src_basic.into_int_value();
                                if src_int.get_type().get_bit_width() == 8 {
                                    let zero = src_int.get_type().const_zero();
                                    let cmp = b.build_int_compare(
                                        IntPredicate::EQ,
                                        src_int,
                                        zero,
                                        labels::LL_LNOT,
                                    )?;
                                    inst.erase_from_basic_block();
                                    return Ok(cmp.into());
                                }
                            }
                        }
                    }
                }
            }
            b.build_not(int_v, labels::LL_LNOT)?.into()
        }
        UnaryOp::BitNot => b.build_not(v.into_int_value(), labels::LL_BNOT)?.into(),
    })
}

#[cfg(test)]
mod tests;
