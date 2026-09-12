//! Constant-divisor `/` `%` strength reduction — the IR emission that
//! replaces a hardware `idiv` with a multiply/shift sequence so the
//! profile holds at `-O0`, where the backend runs no strength reduction
//! and otherwise keeps a ~40-90-cycle hardware `idiv`.
//!
//! The number theory (the magic-multiply constants) lives in L0 as
//! `axle_common::strength_reduce::signed_magic_64`; the shared `mulhiₛ` IR shape is
//! the kernel's `FnBuilder::mulhi_signed`. This module owns only the LLVM
//! sequence it drives and the constant-safety predicate the guard elision
//! reads — and shares [`shift_and_signbit`] / [`magic_remainder`] with the
//! loop-invariant runtime path in [`super::magic_div`]. Called from
//! [`crate::hir_codegen::ops::arith::arith_int`].

use axle_common::{strength_reduce, IntBits};
use axle_hir::ArithOp;

use axle_codegen_kernel::compare::Signedness;
use axle_codegen_kernel::ir::Int;
use axle_codegen_kernel::widths::SignFill;

use crate::error::CodegenError;
use crate::hir_codegen::ProgramCodegen;
use crate::labels;

/// Rewrite a constant-divisor `/` `%` into a multiply/shift sequence.
/// `None` when `r` is not a constant this handles (the caller then falls
/// through to the guarded `sdiv`/`srem`).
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
///   Only `d ∉ {−1, 0, 1}` reduces; everything else falls through to the
///   guarded `sdiv`/`srem`.
pub(in crate::hir_codegen) fn const_int_div_strength_reduce<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    op: ArithOp,
    l: Int<'ctx>,
    r: Int<'ctx>,
    signed: bool,
) -> Result<Option<Int<'ctx>>, CodegenError> {
    let ty = l.repr();
    let width = ty.bits();

    // Unsigned: only a power-of-two divisor reduces (to `lshr` / `and`
    // mask). Read the divisor *unsigned* — a high-bit-set power of two
    // (`u8` 128, `u16` 32768, `u64` 2^63) is a genuine `2^k`, but its
    // sign-extended i64 is negative and would fail the `>= 2` test,
    // needlessly keeping the hardware `udiv`.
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
            _ => return Ok(None),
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
            _ => return Ok(None),
        };
        return Ok(Some(out));
    }

    // Any other constant divisor → magic-multiply (`d ∉ {−1,0,1}`, signed).
    // Narrow widths (`iN`, N < 64) reuse the proven 64-bit magic *by value*:
    // `x ⊘ C ≡ truncᵢₙ(sextᵢ₆₄(x) ⊘ C)` — sign-extension preserves the value,
    // and the i64 quotient/remainder of an iN-range dividend fits back in iN
    // (`C ∉ {−1,0,1}` rules out the one overflowing quotient, `iN::MIN / −1`).
    if c == 0 || c == 1 || c == -1 {
        return Ok(None);
    }
    if width == 64 {
        return magic_div_i64(cg, op, l, c);
    }
    if width > 64 {
        return Ok(None);
    }
    let i64_ty = cg.types().int(IntBits::B64);
    let l64 = cg.ir().int_s_extend(l, i64_ty, labels::LL_SEXT)?;
    let Some(out64) = magic_div_i64(cg, op, l64, c)? else {
        return Ok(None);
    };
    let out = cg.ir().int_truncate(out64, ty, labels::LL_TRUNC)?;
    Ok(Some(out))
}

/// The 64-bit magic-multiply core: lower `l ⊘ c` for a signed **i64** `l`
/// and constant divisor `c ∉ {−1,0,1}` into `(mulhiₛ(l, M) [± l]) >>ₛ s`
/// plus a sign-bit add, with `(M, s)` the [`strength_reduce::signed_magic_64`] constants for
/// `c`; `%` is `l − q·c`. `l` must be an i64 value and the result is i64 —
/// exact for every input, `i64::MIN` and negative `c` included. Returns
/// `None` only for a non-`Div`/`Mod` op (the caller never passes one).
fn magic_div_i64<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    op: ArithOp,
    l: Int<'ctx>,
    c: i64,
) -> Result<Option<Int<'ctx>>, CodegenError> {
    let ty = l.repr();
    let (magic, s) = strength_reduce::signed_magic_64(c);
    // mulhiₛ(l, M): the shared kernel primitive.
    let m = ty.const_bits(magic as u64, SignFill::SignExtended);
    let mut q = cg.ir().mulhi_signed(l, m, labels::LL_MAGIC_MULHI)?;
    // The magic omits a copy of the numerator when its sign disagrees with M.
    // Selected at compile time from the known `(c, magic)` signs — one `add` /
    // `sub` / nothing, never a `mul` (the constant path must stay lean at
    // `-O0`, which folds nothing); the runtime path reads `add` out of `aux`
    // and emits `add · l` instead.
    if c > 0 && magic < 0 {
        q = cg.ir().int_add(q, l, labels::LL_ADD)?;
    } else if c < 0 && magic > 0 {
        q = cg.ir().int_sub(q, l, labels::LL_SUB)?;
    }
    let s_c = cg.ir().const_exact(ty, i128::from(s))?;
    let quotient = shift_and_signbit(cg, q, s_c)?;
    let out = match op {
        ArithOp::Div => quotient,
        ArithOp::Mod => {
            let d_c = ty.const_bits(c as u64, SignFill::SignExtended);
            magic_remainder(cg, l, quotient, d_c)?
        }
        _ => return Ok(None),
    };
    Ok(Some(out))
}

/// The shift + sign-bit tail shared by the constant-divisor and runtime paths:
/// `q = (q_corrected >>ₛ shift); q + (q >>ᵤ 63)` — the arithmetic shift down by
/// the magic's `shift`, then a `+1` when the result is negative (`+0`
/// otherwise), which converts the shift's floor-toward-`−∞` into division's
/// round-toward-zero. `shift` is an `i64` SSA value: a constant on the const
/// path, `axle_sdiv_magic`'s unpacked field on the runtime path.
pub(in crate::hir_codegen) fn shift_and_signbit<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    q_corrected: Int<'ctx>,
    shift: Int<'ctx>,
) -> Result<Int<'ctx>, CodegenError> {
    let ty = q_corrected.repr();
    let q = cg
        .ir()
        .right_shift(q_corrected, shift, Signedness::Signed, labels::LL_ASHR)?;
    let wm1 = cg.ir().const_exact(ty, 63)?;
    let sign_bit = cg
        .ir()
        .right_shift(q, wm1, Signedness::Unsigned, labels::LL_LSHR)?;
    Ok(cg.ir().int_add(q, sign_bit, labels::LL_MAGIC_Q)?)
}

/// Remainder from a magic quotient: `l − quotient · d` (`d` the divisor).
pub(in crate::hir_codegen) fn magic_remainder<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    l: Int<'ctx>,
    quotient: Int<'ctx>,
    d: Int<'ctx>,
) -> Result<Int<'ctx>, CodegenError> {
    let q_times_d = cg.ir().int_mul(quotient, d, labels::LL_MUL)?;
    Ok(cg.ir().int_sub(l, q_times_d, labels::LL_SUB)?)
}

/// `true` when the constant-folded values of `l` and `r` rule out
/// the two LLVM-`sdiv`/`srem` UB shapes:
///
/// - `r == 0` — division by zero (LLVM produces a poison value)
/// - `l == INT_MIN && r == -1` — signed overflow (same)
///
/// Returns `false` whenever the divisor is non-constant. When the
/// divisor is constant non-zero non-`-1`, both UB shapes are
/// impossible regardless of the dividend, so the guard is dead and
/// gets skipped — same conclusion clang/rustc reach. When the
/// divisor is `-1`, the dividend's value matters; we only skip if
/// the dividend is also a constant non-`INT_MIN`.
pub(in crate::hir_codegen) fn is_const_signed_div_safe<'ctx>(l: Int<'ctx>, r: Int<'ctx>) -> bool {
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
    // Divisor is the constant -1: the only remaining UB shape is
    // `INT_MIN / -1`, so skip the guard only when the dividend is a
    // known constant that isn't `INT_MIN`.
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

/// The unsigned twin of [`is_const_signed_div_safe`]: `true` when the
/// constant-folded divisor rules out the only LLVM-`udiv`/`urem` UB
/// shape, `r == 0` (division by zero, a poison value). `udiv` has no
/// `INT_MIN / -1` overflow shape, so the dividend is irrelevant here.
///
/// Returns `false` whenever the divisor is non-constant — a divisor
/// proven `>= 0` by sema's range analysis may still be `0` at run time,
/// so only a *constant* non-zero value licenses skipping the guard.
pub(in crate::hir_codegen) fn is_const_unsigned_div_safe(r: Int) -> bool {
    matches!(r.sign_extended(), Some(rs) if rs != 0)
}
