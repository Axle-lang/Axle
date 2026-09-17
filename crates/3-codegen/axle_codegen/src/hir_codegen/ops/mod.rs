//! HIR operator lowering — arith, cmp, bit, unary.
//!
//! Logic (`&&` / `||`) lives in a separate module because it
//! needs basic-block branching for short-circuit semantics.
//! Range produces a runtime value and is punted until the stdlib
//! wrappers land.
//!
//! Internal split:
//! - [`arith`]: arithmetic ops (+, -, *, /, %) — integer / float
//!   dispatch, per-block CSE cache.
//! - [`div_guard`]: the div / rem UB guards and the reading of the
//!   node's stamped division facts into an emission plan.
//! - [`cmp`]: comparisons (numeric + pointer-pair shortcut).
//! - [`bit_vector`]: bitwise, shift and `~` over integer-lane vectors.
//! - this file: bitwise + unary ops (small, no auxiliary state).

mod arith;
mod bit_vector;
pub(in crate::hir_codegen) mod cmp;
mod const_div;
mod div_guard;
mod float_intrinsic;
mod guard_msg;
mod magic_div;
mod vector_div_guard;

pub(in crate::hir_codegen) use arith::{arith, arith_float, arith_int, arith_vector};
pub(in crate::hir_codegen) use bit_vector::{bit_vector, complement_vector};
pub(in crate::hir_codegen) use cmp::cmp;
pub(in crate::hir_codegen) use div_guard::SignedDivGuard;
pub(in crate::hir_codegen) use float_intrinsic::lower as lower_float_intrinsic;

use axle_hir::{BitOp, HirBitBinary, HirExpr, HirType, UnaryOp};

use axle_codegen_kernel::compare::{IntCmp, Signedness};
use axle_codegen_kernel::downcast;
use axle_codegen_kernel::ir::{FnBuilder, Int, Value};

use super::{optimization, ProgramCodegen};
use crate::error::CodegenError;
use crate::labels;

/// Lower a bitwise op. `>>` is arithmetic (sign-replicating, `ashr`);
/// `>>>` is logical (zero-fill, `lshr`).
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
///
/// A `Vec` result lowers through [`bit_vector`], where sema has already made
/// both operands the same vector and nothing is reconciled.
pub(in crate::hir_codegen) fn bit<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    b: &HirBitBinary,
    result_ty: &HirType,
) -> Result<Value<'ctx>, CodegenError> {
    // Sema's stamp, restated in the vocabulary the kernel's doors take. The
    // conversion happens here and nowhere below, because everything below asks
    // the same question of it — how the operands' bits are read, by the
    // widening, by the shift's instruction, by its label — and a `bool`
    // carried between them is that question's answer with the question
    // dropped.
    let reading = Signedness::from_signed(b.signedness.is_signed());
    if let HirType::Vec { .. } = result_ty {
        let l = cg.lower_expr(&b.lhs)?;
        let r = cg.lower_expr(&b.rhs)?;
        return bit_vector(cg, b.op, l, r, reading);
    }
    let l = cg.lower_int(&b.lhs)?;
    let r = cg.lower_int(&b.rhs)?;
    Ok(match b.op {
        BitOp::And => {
            let (l, r) = reconcile_bitop_widths(cg.ir(), l, r, reading)?;
            cg.ir().and(l, r, labels::LL_AND)?.into()
        }
        BitOp::Or => {
            let (l, r) = reconcile_bitop_widths(cg.ir(), l, r, reading)?;
            cg.ir().or(l, r, labels::LL_OR)?.into()
        }
        BitOp::Xor => {
            let (l, r) = reconcile_bitop_widths(cg.ir(), l, r, reading)?;
            cg.ir().xor(l, r, labels::LL_XOR)?.into()
        }
        BitOp::Shl => {
            let r = match_shift_width(cg.ir(), l, r)?;
            cg.ir().left_shift(l, r, labels::LL_SHL)?.into()
        }
        // `>>` is the operator whose instruction the *type* decides: it means
        // "keep the sign" on a signed value and "shift in zeros" on an
        // unsigned one. Reading it off the operator instead answered
        // `u32(4000000000) >> 1` with 4147483648.
        BitOp::Shr => {
            let r = match_shift_width(cg.ir(), l, r)?;
            let label = match reading {
                Signedness::Signed => labels::LL_ASHR,
                Signedness::Unsigned => labels::LL_LSHR,
            };
            cg.ir().right_shift(l, r, reading, label)?.into()
        }
        // `>>>` is the spelling that asks for the logical shift outright, so
        // it is logical on both signednesses — that is what it is for.
        BitOp::Ushr => {
            let r = match_shift_width(cg.ir(), l, r)?;
            cg.ir()
                .right_shift(l, r, Signedness::Unsigned, labels::LL_LSHR)?
                .into()
        }
    })
}

/// Widen the narrower operand to the wider type so LLVM's `and` / `or` /
/// `xor` see same-typed operands, extending the way `reading` says.
///
/// The extension is not cosmetic on a bitwise op — it decides the high bits
/// the result carries. On a signed operand `sext` is what preserves the value
/// (`sext i32 -1 to i64` is `-1`, and `-1 & x` must stay a full mask); on an
/// unsigned one `zext` is (`u32(0x80000000)` sign-extended would set all 32
/// high bits of the `i64` and `& ` would keep them).
fn reconcile_bitop_widths<'ctx>(
    fb: FnBuilder<'ctx, '_>,
    l: Int<'ctx>,
    r: Int<'ctx>,
    reading: Signedness,
) -> Result<(Int<'ctx>, Int<'ctx>), CodegenError> {
    let lhs_bits = l.bits();
    let rhs_bits = r.bits();
    if lhs_bits == rhs_bits {
        return Ok((l, r));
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
        Ok((ext, r))
    } else {
        Ok((l, ext))
    }
}

/// Truncate or zero-extend the shift count `r` to the bit width of
/// `l` so LLVM's `shl` / `ashr` / `lshr` see same-typed operands.
/// `zext` for narrow → wide (the count is always non-negative), and
/// `trunc` for wide → narrow — anything above the LHS bit width is
/// poison behaviour by the LLVM langref anyway, so trimming high
/// bits matches the language semantics.
fn match_shift_width<'ctx>(
    fb: FnBuilder<'ctx, '_>,
    l: Int<'ctx>,
    r: Int<'ctx>,
) -> Result<Int<'ctx>, CodegenError> {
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

pub(in crate::hir_codegen) fn unary<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    op: UnaryOp,
    operand: &HirExpr,
    result_ty: &HirType,
) -> Result<Value<'ctx>, CodegenError> {
    let v = cg.lower_expr(operand)?;
    match op {
        UnaryOp::Neg => lower_neg(cg, v, result_ty),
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

/// `-x` — float `fneg` (carrying the function's fast-math flags) or
/// integer two's-complement `neg`.
fn lower_neg<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    v: Value<'ctx>,
    result_ty: &HirType,
) -> Result<Value<'ctx>, CodegenError> {
    if result_ty.is_float() {
        let fneg = cg.ir().float_neg(
            downcast::expect_float(v, "float negation operand is a float")?,
            labels::LL_FNEG,
        )?;
        optimization::fast_math::apply_to_float(fneg, cg.state.bindings.current_fp_mode);
        return Ok(fneg.into());
    }
    Ok(cg
        .ir()
        .int_neg(
            downcast::expect_int(v, "integer negation operand is an integer")?,
            labels::LL_NEG,
        )?
        .into())
}

/// `!x` — bool negation. Peephole: `!(trunc i8 → i1)` (the shape
/// indexing a `bool[N]` array produces) lowers straight to
/// `icmp eq i8 src, 0`, skipping the intermediate `xor i1 …, true` —
/// what LLVM instcombine reaches at -O2+.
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
        // Drop the now-dead `trunc i8 -> i1` the peephole bypassed. The
        // operand is normally freshly produced by this `!` site, so the erase
        // usually takes; when the trunc is shared it refuses, and LLVM's own
        // instcombine folds the redundant pair at `-O1` and above.
        if let Some(trunc) = int_v.instruction() {
            trunc.erase_if_unused();
        }
        return Ok(cmp.into());
    }
    Ok(cg.ir().not(int_v, labels::LL_LNOT)?.into())
}

/// The `i8` source of a `trunc i8 → i1` value, when `int_v` is exactly
/// that shape — the operand the `!bool[i]` peephole rewrites. `None`
/// for any other value (the general `not` path applies).
fn bool_trunc_source(int_v: Int<'_>) -> Option<Int<'_>> {
    if int_v.bits() != 1 {
        return None;
    }
    int_v.defining_truncation().filter(|src| src.bits() == 8)
}

#[cfg(test)]
mod tests;
