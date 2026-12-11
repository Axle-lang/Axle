//! HIR operator lowering: arith, cmp, bit, unary.
//!
//! Logic (`&&` / `||`) lives in a separate module because short-circuit
//! semantics need basic-block branching.
//!
//! - [`mod@arith`]: `+ - * / %`, integer / float dispatch, per-block CSE cache.
//! - [`div_guard`]: the div / rem UB guards and the reading of the node's
//!   stamped division facts into an emission plan.
//! - [`mod@cmp`]: comparisons (numeric + pointer-pair shortcut).
//! - [`mod@bit_vector`]: bitwise, shift and `~` over integer-lane vectors.
//! - [`mod@atomic`], [`mod@float_intrinsic`]: the stdlib atomic-cell methods and float
//!   intrinsics lowered inline.
//! - this file: scalar bitwise + unary ops (small, no auxiliary state).

mod arith;
mod atomic;
mod bit_vector;
pub(in crate::hir_codegen) mod cmp;
mod const_div;
mod div_guard;
mod float_intrinsic;
mod guard_msg;
mod magic_div;
pub(in crate::hir_codegen) mod overflow;
mod vector_div_guard;
mod vector_math;

pub(in crate::hir_codegen) use arith::{
    arith, arith_float, arith_int, arith_vector, ArithOperands,
};
pub(in crate::hir_codegen) use atomic::lower as lower_atomic;
pub(in crate::hir_codegen) use bit_vector::{bit_vector, complement_vector, VectorBitOperands};
pub(in crate::hir_codegen) use cmp::cmp;
pub(in crate::hir_codegen) use div_guard::{DivGuardClauses, DivPlan};
pub(in crate::hir_codegen) use float_intrinsic::lower as lower_float_intrinsic;
pub(in crate::hir_codegen) use overflow::{lower_int, CheckedOp, IntOperands, OverflowPlan};
pub(in crate::hir_codegen) use vector_math::{
    lower as lower_vector_math, offered as offered_vector_math,
};

use axle_hir::{BitOp, HirBitBinary, HirType, HirUnaryExpr, OverflowSafety, UnaryOp};

use axle_codegen_llvm_kernel::compare::{IntCmp, Signedness};
use axle_codegen_llvm_kernel::downcast;
use axle_codegen_llvm_kernel::ir::{FnBuilder, Int, Value};

use super::{optimization, ProgramCodegen};
use crate::error::CodegenError;
use crate::labels;

/// The two integer operands of a bitwise op.
#[derive(Clone, Copy)]
struct BitOperands<'ctx> {
    lhs: Int<'ctx>,
    rhs: Int<'ctx>,
}

/// Lowers a bitwise op: `>>` is arithmetic (sign-replicating, `ashr`) on a
/// signed value and logical on an unsigned one, `>>>` always logical (`lshr`).
///
/// **Widths are reconciled here, not left to sema.** LLVM's `and` / `or` /
/// `xor` / `shl` / `lshr` / `ashr` require both operands to share an integer
/// type, and `a & 1` arrives with `a : i64` beside an `i32`-defaulted literal.
/// The mismatch is no diagnostic: the IR printer and verifier wave it through,
/// the bitcode writer encodes wrong record arities, and the reader rejects the
/// module with `Invalid record`. The narrow side therefore widens to the wider,
/// `sext` for the symmetric ops (by `reading`) and `zext` for a shift count,
/// which is never negative.
///
/// A `Vec` result lowers through [`bit_vector()`], where sema has already made
/// both operands the same vector.
pub(in crate::hir_codegen) fn bit<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    b: &HirBitBinary,
    result_ty: &HirType,
) -> Result<Value<'ctx>, CodegenError> {
    // Sema's stamp in the kernel's vocabulary, converted once here since every
    // callee below asks how the operands' bits are read; a `bool` would drop
    // the question.
    let reading = Signedness::from_signed(b.signedness.is_signed());
    if let HirType::Vec { .. } = result_ty {
        let l = cg.lower_expr(&b.lhs)?;
        let r = cg.lower_expr(&b.rhs)?;
        let operands = VectorBitOperands {
            op: b.op,
            lhs: l,
            rhs: r,
        };
        return bit_vector(cg, operands, reading);
    }
    let l = cg.lower_int(&b.lhs)?;
    let r = cg.lower_int(&b.rhs)?;
    let operands = BitOperands { lhs: l, rhs: r };
    Ok(match b.op {
        BitOp::And => {
            let BitOperands { lhs, rhs } = reconcile_bitop_widths(cg.ir(), operands, reading)?;
            cg.ir().and(lhs, rhs, labels::LL_AND)?.into()
        }
        BitOp::Or => {
            let BitOperands { lhs, rhs } = reconcile_bitop_widths(cg.ir(), operands, reading)?;
            cg.ir().or(lhs, rhs, labels::LL_OR)?.into()
        }
        BitOp::Xor => {
            let BitOperands { lhs, rhs } = reconcile_bitop_widths(cg.ir(), operands, reading)?;
            cg.ir().xor(lhs, rhs, labels::LL_XOR)?.into()
        }
        BitOp::Shl => {
            let r = match_shift_width(cg.ir(), operands)?;
            cg.ir().left_shift(l, r, labels::LL_SHL)?.into()
        }

        // The *type* decides `>>`: keep the sign on a signed value, shift in
        // zeros on an unsigned one. `ashr` regardless would answer
        // `u32(4000000000) >> 1` with 4147483648.
        BitOp::Shr => {
            let r = match_shift_width(cg.ir(), operands)?;
            let label = match reading {
                Signedness::Signed => labels::LL_ASHR,
                Signedness::Unsigned => labels::LL_LSHR,
            };
            cg.ir().right_shift(l, r, reading, label)?.into()
        }

        // `>>>` asks for the logical shift outright, on both signednesses.
        BitOp::Ushr => {
            let r = match_shift_width(cg.ir(), operands)?;
            cg.ir()
                .right_shift(l, r, Signedness::Unsigned, labels::LL_LSHR)?
                .into()
        }
    })
}

/// Widens the narrower operand to the wider type so LLVM's `and` / `or` / `xor`
/// see same-typed operands, extending the way `reading` says.
///
/// The extension decides the high bits the result carries. `sext` preserves a
/// signed value (`sext i32 -1 to i64` is `-1`, and `-1 & x` must stay a full
/// mask); `zext` preserves an unsigned one (`u32(0x80000000)` sign-extended
/// would set all 32 high bits of the `i64`, and `&` would keep them).
fn reconcile_bitop_widths<'ctx>(
    fb: FnBuilder<'ctx, '_>,
    operands: BitOperands<'ctx>,
    reading: Signedness,
) -> Result<BitOperands<'ctx>, CodegenError> {
    let BitOperands { lhs: l, rhs: r } = operands;
    let lhs_bits = l.bits();
    let rhs_bits = r.bits();
    if lhs_bits == rhs_bits {
        return Ok(operands);
    }
    let (narrow, wide_ty, label) = if lhs_bits < rhs_bits {
        (l, r.repr(), labels::LL_BITOP_LHS_WIDEN)
    } else {
        (r, l.repr(), labels::LL_BITOP_RHS_WIDEN)
    };
    let ext = match reading {
        Signedness::Signed => fb.int_s_extend(narrow, wide_ty, label)?,
        Signedness::Unsigned => fb.int_z_extend(narrow, wide_ty, label)?,
    };
    if lhs_bits < rhs_bits {
        Ok(BitOperands { lhs: ext, rhs: r })
    } else {
        Ok(BitOperands { lhs: l, rhs: ext })
    }
}

/// Brings the shift count `r` to the bit width of `l` so LLVM's `shl` / `ashr` /
/// `lshr` see same-typed operands: `zext` when narrower (a count is never
/// negative), `trunc` when wider, since a count above the LHS width is poison in
/// the LLVM langref anyway.
fn match_shift_width<'ctx>(
    fb: FnBuilder<'ctx, '_>,
    operands: BitOperands<'ctx>,
) -> Result<Int<'ctx>, CodegenError> {
    let BitOperands { lhs: l, rhs: r } = operands;
    let lhs_bits = l.bits();
    let rhs_bits = r.bits();
    if lhs_bits == rhs_bits {
        return Ok(r);
    }
    let lhs_ty = l.repr();
    let cast = if rhs_bits < lhs_bits {
        fb.int_z_extend(r, lhs_ty, labels::LL_SHIFT_COUNT_ZEXT)?
    } else {
        fb.int_truncate(r, lhs_ty, labels::LL_SHIFT_COUNT_TRUNC)?
    };
    Ok(cast)
}

/// Lowers `-x`, `!x` and `~x`.
pub(in crate::hir_codegen) fn unary<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    unary: &HirUnaryExpr,
    result_ty: &HirType,
) -> Result<Value<'ctx>, CodegenError> {
    let v = cg.lower_expr(&unary.operand)?;
    match unary.op {
        UnaryOp::Neg => lower_neg(cg, v, result_ty, unary.exactness),
        UnaryOp::LogicalNot => lower_logical_not(cg, v),
        UnaryOp::BitNot if matches!(result_ty, HirType::Vec { .. }) => complement_vector(cg, v),
        UnaryOp::BitNot => Ok(cg
            .ir()
            .not(
                downcast::expect_int(v, "bitwise-not (~) operand is an integer")?,
                labels::LL_BNOT,
            )?
            .into()),
    }
}

/// `-x`: float `fneg` (carrying the function's fast-math flags) or integer
/// two's-complement `neg`, as the node's `exactness` says.
fn lower_neg<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    v: Value<'ctx>,
    result_ty: &HirType,
    exactness: OverflowSafety,
) -> Result<Value<'ctx>, CodegenError> {
    if result_ty.is_float() {
        let fneg = cg.ir().float_neg(
            downcast::expect_float(v, "float negation operand is a float")?,
            labels::LL_FNEG,
        )?;
        optimization::fast_math::apply_to_float(fneg, cg.current_fp_mode());
        return Ok(fneg.into());
    }
    // `-x` is `0 - x`, and the exact result of that leaves the width only at the
    // minimum of a signed type (or for any non-zero unsigned operand): the node
    // keeps its check unless sema stamped the operand above that minimum.
    let operand = downcast::expect_int(v, "integer negation operand is an integer")?;
    let plan = OverflowPlan {
        op: CheckedOp::Neg,
        safety: exactness,
        signedness: result_ty.scalar_signedness(),
    };
    let negated = IntOperands {
        lhs: operand.repr().const_zero(),
        rhs: operand,
    };
    Ok(overflow::lower_int(cg, plan, negated)?.into())
}

/// `!x` on a bool. Peephole: `!(trunc i8 → i1)`, the shape indexing a `bool[N]`
/// produces, lowers straight to `icmp eq i8 src, 0` instead of `xor i1 …, true`.
fn lower_logical_not<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    v: Value<'ctx>,
) -> Result<Value<'ctx>, CodegenError> {
    let int_v = downcast::expect_int(v, "logical-not (!) operand is an integer")?;
    if let Some(src) = bool_trunc_source(int_v) {
        let zero = src.repr().const_zero();
        let cmp = cg
            .ir()
            .int_compare(IntCmp::Eq, src, zero, labels::LL_LNOT)?;
        // Erases the `trunc` the peephole bypassed; a shared one refuses, and
        // the `icmp` over it is left for `instcombine`, which the `-O1`
        // canonicalisation does not run.
        if let Some(trunc) = int_v.instruction() {
            trunc.erase_if_unused();
        }
        return Ok(cmp.into());
    }
    Ok(cg.ir().not(int_v, labels::LL_LNOT)?.into())
}

/// The `i8` source of `int_v` when it is exactly a `trunc i8 → i1`, the operand
/// the `!bool[i]` peephole rewrites; `None` for any other value.
fn bool_trunc_source(int_v: Int<'_>) -> Option<Int<'_>> {
    if int_v.bits() != 1 {
        return None;
    }
    int_v.defining_truncation().filter(|src| src.bits() == 8)
}

#[cfg(test)]
mod tests;
