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

pub(in crate::hir_codegen) use arith::{arith, arith_int};
pub(in crate::hir_codegen) use cmp::cmp;

use super::ProgramCodegen;
use crate::error::CodegenError;
use crate::labels;
use axle_hir::{BitOp, HirExpr, HirType, UnaryOp};
use inkwell::values::BasicValueEnum;
use inkwell::IntPredicate;

use super::numeric::is_float;

/// Lower a bitwise op. Shifts use arithmetic (signed) right.
///
/// LLVM's `and` / `or` / `xor` / `shl` / `lshr` / `ashr`
/// instructions all require both operands to have the same integer
/// type. Sema does not always insert an explicit cast — `a & 1` or
/// `a << 6` typically arrive with `a : i64` and a small literal
/// typed `i32` by default. Without the reconciliation below,
/// codegen emits `and i64 %0, i32 1` : the LLVM IR text printer
/// accepts it (the verifier short-circuits the width-mismatch
/// diagnostic), but the binary bitcode writer encodes it with
/// mismatched record arities and the bitcode reader rejects the
/// result with `Invalid record (Producer / Reader …)`. Reconcile
/// widths up-front so every bitwise op round-trips through bitcode.
///
/// Reconciliation policy : widen the narrow side to the wider type
/// via `sext` (for the symmetric ops where sign matters semantically
/// — and / or / xor on signed ints) or `zext` for shift counts (the
/// count is always non-negative). When the narrow side is also the
/// constant, sema's default literal type is `i32` and we widen it ;
/// when both are dynamic with mismatched widths the result is the
/// wider type, matching C's usual-arithmetic-conversion rule.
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
        BitOp::And => {
            let (l, r) = reconcile_bitop_widths(b, l, r)?;
            b.build_and(l, r, labels::LL_AND)?.into()
        }
        BitOp::Or => {
            let (l, r) = reconcile_bitop_widths(b, l, r)?;
            b.build_or(l, r, labels::LL_OR)?.into()
        }
        BitOp::Xor => {
            let (l, r) = reconcile_bitop_widths(b, l, r)?;
            b.build_xor(l, r, labels::LL_XOR)?.into()
        }
        BitOp::Shl => {
            let r = match_shift_width(b, l, r)?;
            b.build_left_shift(l, r, labels::LL_SHL)?.into()
        }
        BitOp::Shr => {
            let r = match_shift_width(b, l, r)?;
            b.build_right_shift(l, r, true, labels::LL_ASHR)?.into()
        }
    })
}

/// Sign-extend the narrower operand to the wider type so LLVM's
/// `and` / `or` / `xor` see same-typed operands. Bitwise semantics
/// over a sign-extended value match the source language (every
/// representable bit pattern is preserved on widening), so `sext`
/// is the correct widening op even for unsigned-looking literals
/// like `0xff` — the constant fits in `i32`, and `sext i32 0xff to
/// i64` yields `0x00000000_000000ff`.
fn reconcile_bitop_widths<'ctx>(
    b: &inkwell::builder::Builder<'ctx>,
    l: inkwell::values::IntValue<'ctx>,
    r: inkwell::values::IntValue<'ctx>,
) -> Result<
    (
        inkwell::values::IntValue<'ctx>,
        inkwell::values::IntValue<'ctx>,
    ),
    CodegenError,
> {
    let lhs_bits = l.get_type().get_bit_width();
    let rhs_bits = r.get_type().get_bit_width();
    if lhs_bits == rhs_bits {
        return Ok((l, r));
    }
    if lhs_bits < rhs_bits {
        let l_ext = b.build_int_s_extend(l, r.get_type(), labels::LL_BITOP_LHS_SEXT)?;
        Ok((l_ext, r))
    } else {
        let r_ext = b.build_int_s_extend(r, l.get_type(), labels::LL_BITOP_RHS_SEXT)?;
        Ok((l, r_ext))
    }
}

/// Truncate or zero-extend the shift count `r` to the bit width of
/// `l` so LLVM's `shl` / `ashr` / `lshr` see same-typed operands.
/// `zext` for narrow → wide (the count is always non-negative), and
/// `trunc` for wide → narrow — anything above the LHS bit width is
/// poison behaviour by the LLVM langref anyway, so trimming high
/// bits matches the language semantics.
fn match_shift_width<'ctx>(
    b: &inkwell::builder::Builder<'ctx>,
    l: inkwell::values::IntValue<'ctx>,
    r: inkwell::values::IntValue<'ctx>,
) -> Result<inkwell::values::IntValue<'ctx>, CodegenError> {
    let lhs_bits = l.get_type().get_bit_width();
    let rhs_bits = r.get_type().get_bit_width();
    if lhs_bits == rhs_bits {
        return Ok(r);
    }
    let lhs_ty = l.get_type();
    let cast = if rhs_bits < lhs_bits {
        b.build_int_z_extend(r, lhs_ty, labels::LL_SHIFT_COUNT_ZEXT)?
    } else {
        b.build_int_truncate(r, lhs_ty, labels::LL_SHIFT_COUNT_TRUNC)?
    };
    Ok(cast)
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
