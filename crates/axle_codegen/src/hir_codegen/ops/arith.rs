//! Arithmetic op lowering: the `arith` dispatcher (scalar int / float
//! and SIMD vector), the shared `build_int_op` / `build_float_op`
//! opcode tables, the per-block integer CSE cache, the signed-div and
//! float-div UB guards, and `FpMode` fast-math stamping.

use crate::error::{msg, CodegenError};
use crate::hir_codegen::numeric::coerce_numeric;
use crate::hir_codegen::optimization::fast_math;
use crate::hir_codegen::ProgramCodegen;
use crate::labels;
use axle_hir::{ArithOp, HirExpr, HirType};
use inkwell::builder::Builder;
use inkwell::values::{BasicValueEnum, FloatMathValue, FloatValue, IntMathValue, IntValue};

/// Lower an arithmetic binary op. Dispatches on whether both
/// operands are floats; integer ops use signed semantics.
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
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let l = cg.lower_expr(lhs)?;
    let r = cg.lower_expr(rhs)?;
    // SIMD vector arithmetic: both operands must already be the same
    // `<lanes x elem>` shape per sema's `promote_numeric` rule. inkwell
    // routes vector add/sub/mul/div through the same scalar builders
    // as long as both operands carry the matching `VectorType`.
    if matches!(result_ty, HirType::Vec { .. }) {
        return arith_vector(cg, op, l, r);
    }
    let l = coerce_numeric(cg, l, result_ty)?;
    let r = coerce_numeric(cg, r, result_ty)?;
    if result_ty.is_float() {
        let lf = l.into_float_value();
        let rf = r.into_float_value();
        Ok(arith_float(cg, op, lf, rf)?.into())
    } else {
        let li = l.into_int_value();
        let ri = r.into_int_value();
        if let Some(hit) = lookup_int_arith_cache(cg, op, li, ri) {
            return Ok(hit);
        }
        let out = arith_int(cg, op, li, ri)?;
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
    b: &Builder<'ctx>,
    op: ArithOp,
    l: T,
    r: T,
) -> Result<T, CodegenError> {
    Ok(match op {
        ArithOp::Add => b.build_float_add(l, r, labels::LL_FADD)?,
        ArithOp::Sub => b.build_float_sub(l, r, labels::LL_FSUB)?,
        ArithOp::Mul => b.build_float_mul(l, r, labels::LL_FMUL)?,
        ArithOp::Div => b.build_float_div(l, r, labels::LL_FDIV)?,
        ArithOp::Mod => b.build_float_rem(l, r, labels::LL_FREM)?,
    })
}

/// Emit the `op` signed-integer instruction for any inkwell int-math
/// value — scalar `IntValue` or a `<N x i>` `VectorValue`. Single home
/// for the op→builder table shared by the scalar (`arith_int`) and
/// vector (`arith_vector`) integer paths; div / rem use the signed
/// builders, and the `INT_MIN / -1` guard is the caller's job.
fn build_int_op<'ctx, T: IntMathValue<'ctx>>(
    b: &Builder<'ctx>,
    op: ArithOp,
    l: T,
    r: T,
) -> Result<T, CodegenError> {
    Ok(match op {
        ArithOp::Add => b.build_int_add(l, r, labels::LL_ADD)?,
        ArithOp::Sub => b.build_int_sub(l, r, labels::LL_SUB)?,
        ArithOp::Mul => b.build_int_mul(l, r, labels::LL_MUL)?,
        ArithOp::Div => b.build_int_signed_div(l, r, labels::LL_SDIV)?,
        ArithOp::Mod => b.build_int_signed_rem(l, r, labels::LL_SREM)?,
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
fn arith_vector<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    op: ArithOp,
    l: BasicValueEnum<'ctx>,
    r: BasicValueEnum<'ctx>,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let lv = l.into_vector_value();
    let rv = r.into_vector_value();
    // Same UB shapes as the scalar guards, lifted lane-wise: a zero
    // divisor lane (poison for `sdiv`, `±Inf` for `fdiv`) or an
    // `INT_MIN / -1` lane aborts before the op, so vector `/` `%`
    // behaves like its scalar counterpart instead of silently
    // producing poison.
    if matches!(op, ArithOp::Div | ArithOp::Mod) {
        emit_vector_div_guard(cg, lv, rv)?;
    }
    if lv.get_type().get_element_type().is_float_type() {
        let out = build_float_op(&cg.mcg.builder, op, lv, rv)?;
        if let Some(inst) = out.as_instruction() {
            fast_math::apply_to_instruction(inst, cg.state.bindings.current_fp_mode);
        }
        Ok(out.into())
    } else {
        Ok(build_int_op(&cg.mcg.builder, op, lv, rv)?.into())
    }
}

/// Emit the lane-wise divisor guard for a vector `Div` / `Mod`: build
/// the per-lane "bad divisor" `<N x i1>` mask (zero lane; plus the
/// `INT_MIN / -1` lane for integers), fold it to one `i1` through
/// `llvm.vector.reduce.or`, and route it into the shared
/// `emit_runtime_guard` abort. Mirrors `emit_signed_div_guard` /
/// `emit_float_div_guard` so a vector op can never produce a poison
/// or `±Inf` lane the scalar equivalent would have trapped on.
fn emit_vector_div_guard<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    lv: inkwell::values::VectorValue<'ctx>,
    rv: inkwell::values::VectorValue<'ctx>,
) -> Result<(), CodegenError> {
    use crate::hir_codegen::runtime::call_builder::emit_runtime_guard;
    use inkwell::{FloatPredicate, IntPredicate};

    let vec_ty = rv.get_type();
    let lanes = vec_ty.get_size();
    let (bad_vec, panic_msg) = if vec_ty.get_element_type().is_float_type() {
        let zero = vec_ty.const_zero();
        let bad = cg.mcg.builder.build_float_compare(
            FloatPredicate::OEQ,
            rv,
            zero,
            labels::LL_VDIV_GUARD_RZERO,
        )?;
        (bad, "vector float division: a lane divisor is zero")
    } else {
        let builder = &cg.mcg.builder;
        let zero = vec_ty.const_zero();
        let elem = vec_ty.get_element_type().into_int_type();
        let neg_one_lane = elem.const_all_ones();
        let width = elem.get_bit_width();
        let int_min_u64: u64 = if width >= 64 {
            1u64 << 63
        } else {
            1u64 << (width - 1)
        };
        let int_min_lane = elem.const_int(int_min_u64, false);
        let neg_one = splat_int(neg_one_lane, lanes);
        let int_min = splat_int(int_min_lane, lanes);

        let r_is_zero =
            builder.build_int_compare(IntPredicate::EQ, rv, zero, labels::LL_VDIV_GUARD_RZERO)?;
        let r_is_neg_one = builder.build_int_compare(
            IntPredicate::EQ,
            rv,
            neg_one,
            labels::LL_VDIV_GUARD_RNEG1,
        )?;
        let l_is_min =
            builder.build_int_compare(IntPredicate::EQ, lv, int_min, labels::LL_VDIV_GUARD_LMIN)?;
        let overflow = builder.build_and(r_is_neg_one, l_is_min, labels::LL_VDIV_GUARD_OVF)?;
        let bad = builder.build_or(r_is_zero, overflow, labels::LL_VDIV_GUARD_BAD)?;
        (
            bad,
            "vector signed division: a lane divisor is zero or triggers \
             INT_MIN / -1 overflow",
        )
    };

    // Fold `<N x i1>` to one `i1` via `llvm.vector.reduce.or.vNi1`.
    let intrinsic_name = labels::ll_reduce_or_i1_intrinsic(lanes);
    let bool_ty = cg.context.bool_type();
    let fn_ty = bool_ty.fn_type(&[bad_vec.get_type().into()], false);
    let func = cg
        .mcg
        .module
        .get_function(&intrinsic_name)
        .unwrap_or_else(|| cg.mcg.module.add_function(&intrinsic_name, fn_ty, None));
    let site = cg
        .mcg
        .builder
        .build_call(func, &[bad_vec.into()], labels::LL_VDIV_GUARD_ANY)?;
    let any_bad = crate::hir_codegen::ctx::llvm_helpers::call_site_basic(site)
        .ok_or_else(|| crate::error::internal_err(msg::VECTOR_DIV_GUARD_NO_REDUCE_VALUE))?
        .into_int_value();

    emit_runtime_guard(
        cg,
        any_bad,
        labels::LL_VDIV_GUARD_PANIC,
        labels::LL_VDIV_GUARD_OK,
        labels::LL_VDIV_GUARD_ABORT,
        panic_msg,
    )
}

/// Build a `<lanes x iN>` constant vector with every lane set to
/// `lane` — the splat shape the guard's compare operands need.
fn splat_int(lane: IntValue<'_>, lanes: u32) -> inkwell::values::VectorValue<'_> {
    let lanes_vec: Vec<IntValue<'_>> = std::iter::repeat_n(lane, lanes as usize).collect();
    inkwell::types::VectorType::const_vector(&lanes_vec)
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
pub(in crate::hir_codegen) fn arith_int<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    op: ArithOp,
    l: IntValue<'ctx>,
    r: IntValue<'ctx>,
) -> Result<IntValue<'ctx>, CodegenError> {
    if matches!(op, ArithOp::Div | ArithOp::Mod) && !is_const_signed_div_safe(l, r) {
        emit_signed_div_guard(cg, l, r)?;
    }
    build_int_op(&cg.mcg.builder, op, l, r)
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

    let builder = &cg.mcg.builder;
    let int_ty = l.get_type();
    let zero = int_ty.const_zero();
    let neg_one = int_ty.const_all_ones();
    let width = int_ty.get_bit_width();
    // INT_MIN as a width-correct constant: 1 << (width - 1) sets the
    // sign bit and clears the rest. `const_int_arbitrary_precision`
    // would be cleaner but `const_int(0x8000…, false)` works for
    // every supported width and matches LLVM's IntegerType layout.
    let int_min_u64: u64 = if width >= 64 {
        1u64 << 63
    } else {
        1u64 << (width - 1)
    };
    let int_min = int_ty.const_int(int_min_u64, false);

    let r_is_zero =
        builder.build_int_compare(IntPredicate::EQ, r, zero, labels::LL_SDIV_GUARD_RZERO)?;
    let r_is_neg_one =
        builder.build_int_compare(IntPredicate::EQ, r, neg_one, labels::LL_SDIV_GUARD_RNEG1)?;
    let l_is_min =
        builder.build_int_compare(IntPredicate::EQ, l, int_min, labels::LL_SDIV_GUARD_LMIN)?;
    let overflow = builder.build_and(r_is_neg_one, l_is_min, labels::LL_SDIV_GUARD_OVF)?;
    let bad = builder.build_or(r_is_zero, overflow, labels::LL_SDIV_GUARD_BAD)?;

    // Shared `emit_runtime_guard` owns panic_bb / ok_bb /
    // cond_branch / position_at_end. This site only builds the
    // diagnostic condition.
    emit_runtime_guard(
        cg,
        bad,
        labels::LL_SDIV_GUARD_PANIC,
        labels::LL_SDIV_GUARD_OK,
        labels::LL_SDIV_GUARD_ABORT,
        "signed division: divisor is zero or operands trigger \
         INT_MIN / -1 overflow",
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
    let result = build_float_op(&cg.mcg.builder, op, l, r)?;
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
    let bad = cg.mcg.builder.build_float_compare(
        FloatPredicate::OEQ,
        r,
        zero,
        labels::LL_FDIV_GUARD_RZERO,
    )?;
    emit_runtime_guard(
        cg,
        bad,
        labels::LL_FDIV_GUARD_PANIC,
        labels::LL_FDIV_GUARD_OK,
        labels::LL_FDIV_GUARD_ABORT,
        "float division: divisor is zero",
    )
}
