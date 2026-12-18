//! Constant-divisor `/` `%` strength reduction: the IR emission that replaces a
//! hardware `idiv` with a multiply/shift sequence, so the cost holds at `-O0`,
//! where the backend runs no strength reduction.
//!
//! The number theory (the magic-multiply constants) lives in L0 as
//! [`axle_common::strength_reduce::signed_magic_64`]; the shared `mulhiₛ` IR
//! shape is the kernel's `FnBuilder::mulhi_signed`.
//!
//! This module owns the LLVM sequence it drives and the constant-safety
//! predicate the guard elision reads, and shares [`shift_and_signbit`] /
//! [`magic_remainder`] with the loop-invariant runtime path in
//! [`super::magic_div`]. Called from
//! [`crate::ops::arith::arith_int`].

use axle_common::{strength_reduce, IntBits};
use axle_hir_core::ops::ArithOp;
use axle_hir_core::ty::ScalarSignedness;

use axle_codegen_llvm_kernel::compare::Signedness;
use axle_codegen_llvm_kernel::ir::Int;
use axle_codegen_llvm_kernel::widths::SignFill;

use super::arith::ArithOperands;
use crate::error::CodegenError;
use crate::labels;
use crate::ProgramCodegen;

/// A signed 64-bit `/` or `%` by a constant divisor.
#[derive(Clone, Copy)]
struct ConstDivision<'ctx> {
    op: ArithOp,
    dividend: Int<'ctx>,
    divisor: i64,
}

/// Rewrites a constant-divisor `/` `%` into a multiply/shift sequence; `None`
/// when `r` is not a constant this handles (the caller keeps the guarded
/// `sdiv`/`srem`).
///
/// - **Positive power of two** (`2^k`): shifts. Signed division rounds
///   toward zero, so it uses the sign-bias form
///   `q = (l + ((l >>ₛ W−1) >>ᵤ W−k)) >>ₛ k` (exact for every input incl.
///   `INT_MIN`); `%` is `l − (q << k)`. Unsigned is the plain `>>ᵤ` / `&`.
/// - **Any other constant** (`|d| ≥ 2`, signed): a magic-multiply.
///   `q = (mulhiₛ(l, M) [± l]) >>ₛ s` then `+ signbit`, with `(M, s)` the
///   [`strength_reduce::signed_magic_64`] constants for `d`; `%` is `l − q·d`. Exact for
///   every input, `INT_MIN` and negative `d` included. The magic table is
///   64-bit; a narrow operand (`iN`, N < 64) is sign-extended to i64,
///   lowered by the same magic, and the i64 result truncated back to `iN`
///   (value-identical, since `d ∉ {−1, 0, 1}` rules out `iN::MIN / −1`).
///   Where the optimisation level leaves a narrow constant division plain
///   ([`crate::opt_level::OptLevel::keeps_narrow_constant_division_plain`]) a
///   narrow operand falls through to the `sdiv`/`srem`, which the back end
///   lowers to a product as wide as the operand needs.
///   Only `d ∉ {−1, 0, 1}` reduces; everything else falls through to the
///   guarded `sdiv`/`srem`.
pub(crate) fn const_int_div_strength_reduce<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    operands: ArithOperands<Int<'ctx>>,
    signedness: ScalarSignedness,
) -> Result<Option<Int<'ctx>>, CodegenError> {
    let ArithOperands { op, lhs: l, rhs: r } = operands;
    let signed = signedness.is_signed();
    let ty = l.repr();
    let width = ty.bits();

    // Unsigned: only a power-of-two divisor reduces (to `lshr` / `and`). Read
    // the divisor *unsigned* — a high-bit-set power of two (`u8` 128, `u64` 2^63)
    // is a genuine `2^k`, but its sign-extended i64 would fail the `>= 2` test.
    if !signed {
        let Some(u) = r.zero_extended() else {
            return Ok(None);
        };
        if u < 2 || !u.is_power_of_two() {
            return Ok(None);
        }
        let k = u.trailing_zeros();
        let k_c = cg.ir().const_exact(ty, i128::from(k))?;
        let out = match op {
            ArithOp::Div => cg
                .ir()
                .right_shift(l, k_c, Signedness::Unsigned, labels::LL_LSHR)?,
            ArithOp::Mod => {
                let mask = ty.const_bits(u - 1, SignFill::Zeroed);
                cg.ir().and(l, mask, labels::LL_AND)?
            }
            ArithOp::Add | ArithOp::Sub | ArithOp::Mul => return Ok(None),
        };
        return Ok(Some(out));
    }

    // Signed from here: the divisor's signed value drives both the
    // power-of-two sign-bias form and the magic-multiply fallback.
    let Some(c) = r.sign_extended() else {
        return Ok(None);
    };

    // Positive power of two → sign-biased shift sequence.
    if c >= 2 && (c as u64).is_power_of_two() {
        let k = (c as u64).trailing_zeros();
        let k_c = cg.ir().const_exact(ty, i128::from(k))?;
        let wm1 = cg.ir().const_exact(ty, i128::from(width - 1))?;
        let wmk = cg.ir().const_exact(ty, i128::from(width - k))?;
        let sign = cg
            .ir()
            .right_shift(l, wm1, Signedness::Signed, labels::LL_ASHR)?;
        let bias = cg
            .ir()
            .right_shift(sign, wmk, Signedness::Unsigned, labels::LL_LSHR)?;
        let biased = cg.ir().int_add(l, bias, labels::LL_ADD)?;
        let q = cg
            .ir()
            .right_shift(biased, k_c, Signedness::Signed, labels::LL_ASHR)?;
        let out = match op {
            ArithOp::Div => q,
            ArithOp::Mod => {
                let q_shifted = cg.ir().left_shift(q, k_c, labels::LL_SHL)?;
                cg.ir().int_sub(l, q_shifted, labels::LL_SUB)?
            }
            ArithOp::Add | ArithOp::Sub | ArithOp::Mul => return Ok(None),
        };
        return Ok(Some(out));
    }

    // Any other divisor → magic-multiply (`d ∉ {−1,0,1}`). Narrow widths reuse
    // the proven 64-bit magic by value: `sext` to i64 preserves the value, and
    // the quotient of an iN-range dividend fits back in iN.
    if c == 0 || c == 1 || c == -1 {
        return Ok(None);
    }
    if width == 64 {
        return magic_div_i64(
            cg,
            ConstDivision {
                op,
                dividend: l,
                divisor: c,
            },
        );
    }
    if width > 64 || cg.opts.opt_level.keeps_narrow_constant_division_plain() {
        return Ok(None);
    }
    let i64_ty = cg.types().int(IntBits::B64);
    let l64 = cg.ir().int_s_extend(l, i64_ty, labels::LL_SEXT)?;
    let division = ConstDivision {
        op,
        dividend: l64,
        divisor: c,
    };
    let Some(out64) = magic_div_i64(cg, division)? else {
        return Ok(None);
    };
    let out = cg.ir().int_truncate(out64, ty, labels::LL_TRUNC)?;
    Ok(Some(out))
}

/// The 64-bit magic-multiply core: lowers `l ⊘ c` for a signed **i64** `l` and
/// constant divisor `c ∉ {−1,0,1}` into `(mulhiₛ(l, M) [± l]) >>ₛ s` plus a
/// sign-bit add, with `(M, s)` the [`strength_reduce::signed_magic_64`]
/// constants for `c`; `%` is `l − q·c`. Exact for every input, `i64::MIN` and
/// negative `c` included. `None` only for a non-`Div`/`Mod` op, which the caller
/// never passes.
fn magic_div_i64<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    division: ConstDivision<'ctx>,
) -> Result<Option<Int<'ctx>>, CodegenError> {
    let ConstDivision {
        op,
        dividend,
        divisor,
    } = division;
    let ty = dividend.repr();
    let (magic, shift) = strength_reduce::signed_magic_64(divisor);
    let magic_const = ty.const_bits(magic as u64, SignFill::SignExtended);
    let mut high_product = cg
        .ir()
        .mulhi_signed(dividend, magic_const, labels::LL_MAGIC_MULHI)?;
    // The numerator correction is chosen at compile time from the `(divisor, magic)`
    // signs (`add` / `sub` / nothing, never a `mul`).
    if divisor > 0 && magic < 0 {
        high_product = cg.ir().int_add(high_product, dividend, labels::LL_ADD)?;
    } else if divisor < 0 && magic > 0 {
        high_product = cg.ir().int_sub(high_product, dividend, labels::LL_SUB)?;
    }
    let shift_const = cg.ir().const_exact(ty, i128::from(shift))?;
    let quotient = shift_and_signbit(cg, high_product, shift_const)?;
    let out = match op {
        ArithOp::Div => quotient,
        ArithOp::Mod => {
            let divisor_const = ty.const_bits(divisor as u64, SignFill::SignExtended);
            magic_remainder(cg, dividend, quotient, divisor_const)?
        }
        ArithOp::Add | ArithOp::Sub | ArithOp::Mul => return Ok(None),
    };
    Ok(Some(out))
}

/// The shift + sign-bit tail shared by the constant-divisor and runtime paths:
/// `q = (q_corrected >>ₛ shift); q + (q >>ᵤ 63)`.
///
/// The sign-bit add (`+1` when the result is negative) converts the shift's
/// floor-toward-`−∞` into division's round-toward-zero.
///
/// `shift` is an `i64` SSA value: a constant on the const path,
/// `axle_sdiv_magic`'s unpacked field on the runtime path.
pub(crate) fn shift_and_signbit<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    q_corrected: Int<'ctx>,
    shift: Int<'ctx>,
) -> Result<Int<'ctx>, CodegenError> {
    let ty = q_corrected.repr();
    let q = cg
        .ir()
        .right_shift(q_corrected, shift, Signedness::Signed, labels::LL_ASHR)?;
    let wm1 = cg.ir().const_exact(ty, i128::from(ty.bits() - 1))?;
    let sign_bit = cg
        .ir()
        .right_shift(q, wm1, Signedness::Unsigned, labels::LL_LSHR)?;
    Ok(cg.ir().int_add(q, sign_bit, labels::LL_MAGIC_Q)?)
}

/// Remainder from a magic quotient: `l − quotient · d` (`d` the divisor).
pub(crate) fn magic_remainder<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    l: Int<'ctx>,
    quotient: Int<'ctx>,
    d: Int<'ctx>,
) -> Result<Int<'ctx>, CodegenError> {
    let q_times_d = cg.ir().int_mul(quotient, d, labels::LL_MUL)?;
    Ok(cg.ir().int_sub(l, q_times_d, labels::LL_SUB)?)
}

/// Whether the constant-folded values of `l` and `r` rule out the two LLVM
/// `sdiv`/`srem` UB shapes (both poison): `r == 0`, and `l == INT_MIN && r == -1`.
///
/// `false` whenever the divisor is non-constant. A constant divisor other than 0
/// and `-1` makes both impossible whatever the dividend; for `-1` the guard is
/// skipped only when the dividend is also a constant other than `INT_MIN`.
pub(crate) fn is_const_signed_div_safe<'ctx>(l: Int<'ctx>, r: Int<'ctx>) -> bool {
    let Some(rs) = r.sign_extended() else {
        return false;
    };
    if rs == 0 {
        return false;
    }
    if rs != -1 {
        // Non-zero, non-(-1) divisor — neither UB shape can fire.
        return true;
    }
    // Divisor `-1`: only `INT_MIN / -1` remains.
    let Some(ls) = l.sign_extended() else {
        return false;
    };
    let width = l.bits();
    let min = match width {
        8 => i8::MIN as i64,
        16 => i16::MIN as i64,
        32 => i32::MIN as i64,
        64 => i64::MIN,
        _ => return false,
    };
    ls != min
}

/// The unsigned twin of [`is_const_signed_div_safe`]: whether the constant-folded
/// divisor rules out the only `udiv`/`urem` UB shape, `r == 0`. `udiv` has no
/// `INT_MIN / -1` shape, so the dividend is irrelevant.
///
/// `false` whenever the divisor is non-constant: one proven `>= 0` by sema may
/// still be `0` at run time, so only a *constant* non-zero value licenses
/// skipping the guard.
pub(crate) fn is_const_unsigned_div_safe(r: Int) -> bool {
    matches!(r.sign_extended(), Some(rs) if rs != 0)
}

#[cfg(test)]
#[path = "const_div_tests.rs"]
mod tests;
