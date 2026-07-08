//! Arithmetic op lowering: the `arith` dispatcher (scalar int / float
//! and SIMD vector), the shared `build_int_op` / `build_float_op`
//! opcode tables, the per-block integer CSE cache, the signed-div and
//! float-div UB guards, and `FpMode` fast-math stamping.

use super::vector_div_guard::emit_vector_div_guard;
use crate::error::CodegenError;
use crate::hir_codegen::numeric::coerce_numeric;
use crate::hir_codegen::optimization::fast_math;
use crate::hir_codegen::ProgramCodegen;
use crate::labels;
use axle_codegen_kernel::{expect_float, expect_int, expect_vector, FnBuilder};
use axle_hir::{ArithOp, HirExpr, HirType, ScalarSignedness};
use inkwell::values::{BasicValueEnum, FloatMathValue, FloatValue, IntMathValue, IntValue};

/// Lower an arithmetic binary op. Dispatches on whether both
/// operands are floats; integer `div` / `rem` pick the signed vs
/// unsigned instruction from the sema-stamped `signedness` witness.
///
/// Each operand is coerced to `result_ty` before the op so mixed-
/// width pairs like `1_i32 + 2_i64` (where sema widens the HIR node
/// to `I64` but the LHS lowers as `i32`) don't feed mismatched
/// widths to `build_int_add`.
///
/// Integer ops consult a per-block CSE cache keyed on
/// `(op, lhs_id, rhs_id)`: identical SSA operands and the same
/// operator produce identical SSA results, so reuse the previously
/// emitted instruction. Drops e.g. the three identical `(row-1)*50`
/// re-computations the AST shape produces in one Game-of-Life
/// neighbour walk. Float ops are intentionally skipped — see the
/// note on `arith_cache` in `EmitState`.
pub(in crate::hir_codegen) fn arith<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    op: ArithOp,
    lhs: &HirExpr,
    rhs: &HirExpr,
    result_ty: &HirType,
    signedness: ScalarSignedness,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let l = cg.lower_expr(lhs)?;
    let r = cg.lower_expr(rhs)?;
    // SIMD vector arithmetic: both operands must already be the same
    // `<lanes x elem>` shape per sema's `promote_numeric` rule. inkwell
    // routes vector add/sub/mul/div through the same scalar builders
    // as long as both operands carry the matching `VectorType`.
    if let HirType::Vec { signed, .. } = result_ty {
        return arith_vector(cg, op, l, r, *signed);
    }
    let l = coerce_numeric(cg, l, result_ty)?;
    let r = coerce_numeric(cg, r, result_ty)?;
    if result_ty.is_float() {
        let lf = expect_float(l, "float result type coerces the LHS to a float")?;
        let rf = expect_float(r, "float result type coerces the RHS to a float")?;
        Ok(arith_float(cg, op, lf, rf)?.into())
    } else {
        let li = expect_int(l, "non-float arithmetic coerces the LHS to an int")?;
        let ri = expect_int(r, "non-float arithmetic coerces the RHS to an int")?;
        if let Some(hit) = lookup_int_arith_cache(cg, op, li, ri) {
            return Ok(hit);
        }
        let out = arith_int(cg, op, li, ri, signedness)?;
        record_int_arith_cache(cg, op, li, ri, out.into());
        Ok(out.into())
    }
}

/// Emit the `op` float instruction for any inkwell float-math value —
/// scalar `FloatValue` or a `<N x f>` `VectorValue`. The op→builder
/// table lives here alone, so the scalar (`arith_float`) and vector
/// (`arith_vector`) float paths can never drift to a different opcode
/// or label for the same `ArithOp`. This is the bare opcode only: the
/// divisor-zero guard and the `FpMode` fast-math stamp stay the
/// caller's job.
fn build_float_op<'ctx, T: FloatMathValue<'ctx>>(
    fb: FnBuilder<'ctx, '_>,
    op: ArithOp,
    l: T,
    r: T,
) -> Result<T, CodegenError> {
    Ok(match op {
        ArithOp::Add => fb.float_add(l, r, labels::LL_FADD)?,
        ArithOp::Sub => fb.float_sub(l, r, labels::LL_FSUB)?,
        ArithOp::Mul => fb.float_mul(l, r, labels::LL_FMUL)?,
        ArithOp::Div => fb.float_div(l, r, labels::LL_FDIV)?,
        ArithOp::Mod => fb.float_rem(l, r, labels::LL_FREM)?,
    })
}

/// Emit the `op` integer instruction for any inkwell int-math value —
/// scalar `IntValue` or a `<N x i>` `VectorValue`. Single home for the
/// op→builder table shared by the scalar (`arith_int`) and vector
/// (`arith_vector`) integer paths. `signed` picks `sdiv`/`srem` vs
/// `udiv`/`urem` for div / rem (scalars are always signed; only the
/// unsigned vector lanes pass `false`); the divisor guard is the
/// caller's job.
fn build_int_op<'ctx, T: IntMathValue<'ctx>>(
    fb: FnBuilder<'ctx, '_>,
    op: ArithOp,
    l: T,
    r: T,
    signed: bool,
) -> Result<T, CodegenError> {
    Ok(match op {
        ArithOp::Add => fb.int_add(l, r, labels::LL_ADD)?,
        ArithOp::Sub => fb.int_sub(l, r, labels::LL_SUB)?,
        ArithOp::Mul => fb.int_mul(l, r, labels::LL_MUL)?,
        ArithOp::Div if signed => fb.int_signed_div(l, r, labels::LL_SDIV)?,
        ArithOp::Div => fb.int_unsigned_div(l, r, labels::LL_UDIV)?,
        ArithOp::Mod if signed => fb.int_signed_rem(l, r, labels::LL_SREM)?,
        ArithOp::Mod => fb.int_unsigned_rem(l, r, labels::LL_UREM)?,
    })
}

/// Elementwise arith on `<lanes x elem>` SSA values, routed through the
/// shared `build_float_op` / `build_int_op` tables (inkwell accepts the
/// vector operands directly). Float-lane results take the same `FpMode`
/// stamp as the scalar path, or a vectorised main loop and its scalar
/// tail would carry different fast-math flags on the same `fadd`.
///
/// The per-block integer-arith CSE cache is intentionally skipped: its
/// key shape is `IntValue<'ctx>`, vectors come in as `VectorValue`. The
/// miss is rare (vector arith rarely sits in scalar idiom hot spots).
pub(in crate::hir_codegen) fn arith_vector<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    op: ArithOp,
    l: BasicValueEnum<'ctx>,
    r: BasicValueEnum<'ctx>,
    signed: bool,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let lv = expect_vector(l, "Vec result type lowers the LHS to a SIMD vector")?;
    let rv = expect_vector(r, "Vec result type lowers the RHS to a SIMD vector")?;
    // Same UB shapes as the scalar guards, lifted lane-wise: a zero
    // divisor lane (poison for `sdiv`/`udiv`, `±Inf` for `fdiv`), plus —
    // for signed integer lanes only — the `INT_MIN / -1` overflow lane,
    // abort before the op so vector `/` `%` behaves like its scalar
    // counterpart instead of silently producing poison.
    if matches!(op, ArithOp::Div | ArithOp::Mod) {
        emit_vector_div_guard(cg, lv, rv, signed)?;
    }
    if lv.get_type().get_element_type().is_float_type() {
        let out = build_float_op(cg.ir(), op, lv, rv)?;
        if let Some(inst) = out.as_instruction() {
            fast_math::apply_to_instruction(inst, cg.state.bindings.current_fp_mode);
        }
        Ok(out.into())
    } else {
        Ok(build_int_op(cg.ir(), op, lv, rv, signed)?.into())
    }
}

/// Try the per-block integer-arith cache for a `(op, lhs, rhs)`
/// triple. Returns `Some(V)` when the same triple was emitted
/// earlier in this basic block; `None` otherwise.
fn lookup_int_arith_cache<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    op: ArithOp,
    lhs: IntValue<'ctx>,
    rhs: IntValue<'ctx>,
) -> Option<BasicValueEnum<'ctx>> {
    cg.cached_arith(arith_cache_key(op, lhs, rhs))
}

/// Insert `result` into the per-block integer-arith cache under
/// the `(op, lhs, rhs)` key, so a subsequent identical triple in
/// the same block reuses the SSA value.
fn record_int_arith_cache<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    op: ArithOp,
    lhs: IntValue<'ctx>,
    rhs: IntValue<'ctx>,
    result: BasicValueEnum<'ctx>,
) {
    cg.record_arith(arith_cache_key(op, lhs, rhs), result);
}

/// Build the cache key from `(op, lhs, rhs)`. The op tag comes from
/// [`std::mem::discriminant`] (see [`crate::hir_codegen::ArithCacheKey`])
/// so a new `ArithOp` variant gets a distinct tag automatically; the
/// operand keys are SSA pointer-identity (`LLVMValueRef as u64`).
fn arith_cache_key<'ctx>(
    op: ArithOp,
    lhs: IntValue<'ctx>,
    rhs: IntValue<'ctx>,
) -> crate::hir_codegen::ArithCacheKey {
    use inkwell::values::AsValueRef;
    crate::hir_codegen::ArithCacheKey::for_op(
        op,
        lhs.as_value_ref() as u64,
        rhs.as_value_ref() as u64,
    )
}

/// Lower an integer arithmetic op with the shared signed-div /
/// signed-rem UB guard. Used by both the standalone `BinaryArith`
/// path and the compound `x /= y` path so they share the same abort
/// shape on `r == 0` and `INT_MIN / -1`.
///
/// `signedness` is the sema stamp read off the op node: it selects
/// `sdiv`/`srem` vs `udiv`/`urem` for `Div`/`Mod`. The `INT_MIN / -1`
/// guard is only emitted on the signed path, where that shape is UB
/// (`udiv` has no such overflow). Every current scalar is signed, so
/// today the signed path is taken.
pub(in crate::hir_codegen) fn arith_int<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    op: ArithOp,
    l: IntValue<'ctx>,
    r: IntValue<'ctx>,
    signedness: ScalarSignedness,
) -> Result<IntValue<'ctx>, CodegenError> {
    let signed = signedness.is_signed();
    // Constant `/` `%` → an exact multiply/shift sequence instead of the
    // hardware `idiv` the `-O0` backend keeps (it runs no strength
    // reduction). A power-of-two divisor lowers to shifts; any other
    // constant lowers to a magic-multiply. A constant divisor `≠ 0, ±1` is
    // nonzero and not the `INT_MIN / -1` overflow shape, so the path is
    // UB-guard-free (same conclusion as `is_const_signed_div_safe`).
    if matches!(op, ArithOp::Div | ArithOp::Mod) {
        if let Some(out) = const_int_div_strength_reduce(cg, op, l, r, signed)? {
            return Ok(out);
        }
    }
    if signed && matches!(op, ArithOp::Div | ArithOp::Mod) && !is_const_signed_div_safe(l, r) {
        emit_signed_div_guard(cg, l, r)?;
    }
    build_int_op(cg.ir(), op, l, r, signed)
}

/// Rewrite a constant-divisor `/` `%` into a multiply/shift sequence so the
/// profile holds at `-O0`, where the backend runs no strength reduction and
/// otherwise keeps a ~40-90-cycle hardware `idiv`. `None` when `r` is not a
/// constant this handles.
///
/// - **Positive power of two** (`2^k`): shifts. Signed division rounds
///   toward zero, so it uses the sign-bias form
///   `q = (l + ((l >>ₛ W−1) >>ᵤ W−k)) >>ₛ k` (exact for every input incl.
///   `INT_MIN`); `%` is `l − (q << k)`. Unsigned is the plain `>>ᵤ` / `&`.
/// - **Any other constant** (`|d| ≥ 2`, signed 64-bit): a magic-multiply.
///   `q = (mulhiₛ(l, M) [± l]) >>ₛ s` then `+ signbit`, with `(M, s)` the
///   [`signed_magic_64`] constants for `d`; `%` is `l − q·d`. Exact for
///   every input, `INT_MIN` and negative `d` included. Restricted to i64
///   (the magic table is 64-bit) and `d ∉ {−1, 0, 1}`; everything else
///   falls through to the guarded `sdiv`/`srem`.
fn const_int_div_strength_reduce<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    op: ArithOp,
    l: IntValue<'ctx>,
    r: IntValue<'ctx>,
    signed: bool,
) -> Result<Option<IntValue<'ctx>>, CodegenError> {
    let Some(c) = r.get_sign_extended_constant() else {
        return Ok(None);
    };
    let ty = l.get_type();
    let width = ty.get_bit_width();

    // Positive power of two → shift sequence.
    if c >= 2 && (c as u64).is_power_of_two() {
        let k = (c as u64).trailing_zeros();
        let k_c = ty.const_int(u64::from(k), false);
        if !signed {
            let out = match op {
                ArithOp::Div => cg.ir().right_shift(l, k_c, false, labels::LL_LSHR)?,
                ArithOp::Mod => {
                    let mask = ty.const_int((c as u64) - 1, false);
                    cg.ir().and(l, mask, labels::LL_AND)?
                }
                _ => return Ok(None),
            };
            return Ok(Some(out));
        }
        let wm1 = ty.const_int(u64::from(width - 1), false);
        let wmk = ty.const_int(u64::from(width - k), false);
        let sign = cg.ir().right_shift(l, wm1, true, labels::LL_ASHR)?;
        let bias = cg.ir().right_shift(sign, wmk, false, labels::LL_LSHR)?;
        let biased = cg.ir().int_add(l, bias, labels::LL_ADD)?;
        let q = cg.ir().right_shift(biased, k_c, true, labels::LL_ASHR)?;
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

    // Any other constant divisor → magic-multiply (i64 only; `d ∉ {−1,0,1}`).
    if !signed || width != 64 || c == 0 || c == 1 || c == -1 {
        return Ok(None);
    }
    let (magic, s) = signed_magic_64(c);
    // mulhiₛ(l, M): high 64 bits of the signed 128-bit product.
    let wide = cg.context.i128_type();
    let l_ext = cg.ir().int_s_extend(l, wide, labels::LL_SEXT)?;
    let m_ext = wide.const_int(magic as u64, true);
    let prod = cg.ir().int_mul(l_ext, m_ext, labels::LL_MUL)?;
    let sh = wide.const_int(64, false);
    let hi_wide = cg.ir().right_shift(prod, sh, true, labels::LL_ASHR)?;
    let mut q = cg.ir().int_truncate(hi_wide, ty, labels::LL_TRUNC)?;
    // The magic omits a copy of the numerator when its sign disagrees with M.
    if c > 0 && magic < 0 {
        q = cg.ir().int_add(q, l, labels::LL_ADD)?;
    } else if c < 0 && magic > 0 {
        q = cg.ir().int_sub(q, l, labels::LL_SUB)?;
    }
    if s > 0 {
        let s_c = ty.const_int(u64::from(s), false);
        q = cg.ir().right_shift(q, s_c, true, labels::LL_ASHR)?;
    }
    // Add the sign bit: `+1` for a negative quotient, `+0` otherwise.
    let wm1 = ty.const_int(u64::from(width - 1), false);
    let sign_bit = cg.ir().right_shift(q, wm1, false, labels::LL_LSHR)?;
    let quotient = cg.ir().int_add(q, sign_bit, labels::LL_ADD)?;
    let out = match op {
        ArithOp::Div => quotient,
        ArithOp::Mod => {
            let d_c = ty.const_int(c as u64, true);
            let q_times_d = cg.ir().int_mul(quotient, d_c, labels::LL_MUL)?;
            cg.ir().int_sub(l, q_times_d, labels::LL_SUB)?
        }
        _ => return Ok(None),
    };
    Ok(Some(out))
}

/// Hacker's-Delight signed magic number + shift for division by `d`
/// (`|d| ≥ 2`), 64-bit. `(M, s)` drive `l / d` as
/// `(mulhiₛ(l, M) [± l]) >>ₛ s` plus a sign-bit add. Every intermediate is
/// unsigned 64-bit (mod 2⁶⁴) — the reference algorithm's wrapping domain,
/// so `wrapping_*` is used where a step relies on the modular truncation.
fn signed_magic_64(d: i64) -> (i64, u32) {
    let ad: u64 = d.unsigned_abs();
    let two63: u64 = 1u64 << 63;
    let t: u64 = two63 + u64::from(d < 0);
    let anc: u64 = t - 1 - (t % ad);
    let mut p: u32 = 63;
    let mut q1: u64 = two63 / anc;
    let mut r1: u64 = two63 - q1 * anc;
    let mut q2: u64 = two63 / ad;
    let mut r2: u64 = two63 - q2 * ad;
    loop {
        p += 1;
        q1 = q1.wrapping_mul(2);
        r1 = r1.wrapping_mul(2);
        if r1 >= anc {
            q1 = q1.wrapping_add(1);
            r1 = r1.wrapping_sub(anc);
        }
        q2 = q2.wrapping_mul(2);
        r2 = r2.wrapping_mul(2);
        if r2 >= ad {
            q2 = q2.wrapping_add(1);
            r2 = r2.wrapping_sub(ad);
        }
        let delta = ad - r2;
        if q1 >= delta && (q1 != delta || r1 != 0) {
            break;
        }
    }
    let mut magic = q2.wrapping_add(1) as i64;
    if d < 0 {
        magic = magic.wrapping_neg();
    }
    (magic, p - 64)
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
fn is_const_signed_div_safe<'ctx>(l: IntValue<'ctx>, r: IntValue<'ctx>) -> bool {
    let Some(rs) = r.get_sign_extended_constant() else {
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
    let Some(ls) = l.get_sign_extended_constant() else {
        return false;
    };
    let width = l.get_type().get_bit_width();
    let min = match width {
        8 => i8::MIN as i64,
        16 => i16::MIN as i64,
        32 => i32::MIN as i64,
        64 => i64::MIN,
        _ => return false,
    };
    ls != min
}

/// Emit `if (r == 0 || (r == -1 && l == INT_MIN)) { abort; }`
/// before a signed-div / -rem so LLVM never sees the poison shape.
/// `axle_panic_msg` carries a specific diagnostic to stderr —
/// the user sees the actual cause instead of the generic
/// "unhandled exception at 0x0".
fn emit_signed_div_guard<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    l: IntValue<'ctx>,
    r: IntValue<'ctx>,
) -> Result<(), CodegenError> {
    use crate::hir_codegen::runtime_call::emit_runtime_guard;
    use inkwell::IntPredicate;

    let int_ty = l.get_type();
    let zero = int_ty.const_zero();
    let neg_one = int_ty.const_all_ones();
    let width = int_ty.get_bit_width();
    // INT_MIN as a width-correct constant (sign bit set, rest clear).
    // `const_int_arbitrary_precision` would be cleaner but
    // `const_int(0x8000…, false)` works for every supported width and
    // matches LLVM's IntegerType layout. The bit pattern is the shared
    // `HirType::int_min_u64` so the scalar and vector guards agree.
    let int_min = int_ty.const_int(axle_hir::HirType::int_min_u64(width), false);

    let r_is_zero = cg
        .ir()
        .int_compare(IntPredicate::EQ, r, zero, labels::LL_SDIV_GUARD_RZERO)?;
    let r_is_neg_one =
        cg.ir()
            .int_compare(IntPredicate::EQ, r, neg_one, labels::LL_SDIV_GUARD_RNEG1)?;
    let l_is_min = cg
        .ir()
        .int_compare(IntPredicate::EQ, l, int_min, labels::LL_SDIV_GUARD_LMIN)?;
    let overflow = cg
        .ir()
        .and(r_is_neg_one, l_is_min, labels::LL_SDIV_GUARD_OVF)?;
    let bad = cg.ir().or(r_is_zero, overflow, labels::LL_SDIV_GUARD_BAD)?;

    // Shared `emit_runtime_guard` owns panic_bb / ok_bb /
    // cond_branch / position_at_end. This site only builds the
    // diagnostic condition.
    emit_runtime_guard(
        cg,
        bad,
        labels::LL_SDIV_GUARD_PANIC,
        labels::LL_SDIV_GUARD_OK,
        labels::LL_SDIV_GUARD_ABORT,
        super::guard_msg::SIGNED_DIV,
    )
}

/// Lower a float arithmetic op with the shared divisor-zero guard.
/// Used by both the standalone `BinaryArith` path and the compound
/// `x /= y` path (`assignment::apply_arith_op`) so both abort on a
/// runtime `f / 0.0` / `f % 0.0` instead of silently producing
/// `±Inf` / `NaN`. A literal-zero divisor is already rejected at sema
/// (`binary::arith::is_literal_zero`, E0019), so the runtime guard
/// only fires for a non-literal divisor that turns out to be zero.
pub(in crate::hir_codegen) fn arith_float<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    op: ArithOp,
    l: FloatValue<'ctx>,
    r: FloatValue<'ctx>,
) -> Result<FloatValue<'ctx>, CodegenError> {
    if matches!(op, ArithOp::Div | ArithOp::Mod) && !is_const_nonzero_float(r) {
        emit_float_div_guard(cg, r)?;
    }
    let result = build_float_op(cg.ir(), op, l, r)?;
    // Stamp the function's FpMode flag bundle on the freshly-built
    // float instruction.
    fast_math::apply_to_float(result, cg.state.bindings.current_fp_mode);
    Ok(result)
}

/// `true` when `r` is a compile-time float constant that is not `±0.0`,
/// so the divisor-zero guard is provably dead and can be skipped (the
/// same conclusion sema reaches for a literal divisor). A non-constant
/// or constant-zero divisor returns `false` and keeps the guard.
///
/// A constant `NaN` returns `true` (it is `!= 0.0`) and so skips the
/// guard — intentional: `x / NaN` is `NaN`, not a divide-by-zero
/// divergence to `±Inf`, so there is nothing to trap. The guard targets
/// the zero divisor specifically.
fn is_const_nonzero_float(r: FloatValue<'_>) -> bool {
    matches!(r.get_constant(), Some((v, _)) if v != 0.0)
}

/// Emit `if (r == 0.0) { abort; }` before a float div / rem. The
/// ordered-equal compare (`OEQ`) catches `+0.0` and `-0.0` (both make
/// the division diverge to `±Inf`) while letting a `NaN` divisor
/// through — `x / NaN` is `NaN`, not a zero-divide. `axle_panic_msg`
/// names the cause on stderr.
fn emit_float_div_guard<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    r: FloatValue<'ctx>,
) -> Result<(), CodegenError> {
    use crate::hir_codegen::runtime_call::emit_runtime_guard;
    use inkwell::FloatPredicate;

    let zero = r.get_type().const_zero();
    let bad = cg
        .ir()
        .float_compare(FloatPredicate::OEQ, r, zero, labels::LL_FDIV_GUARD_RZERO)?;
    emit_runtime_guard(
        cg,
        bad,
        labels::LL_FDIV_GUARD_PANIC,
        labels::LL_FDIV_GUARD_OK,
        labels::LL_FDIV_GUARD_ABORT,
        super::guard_msg::FLOAT_DIV,
    )
}
