//! Arithmetic op lowering: the `arith` dispatcher (scalar int / float
//! and SIMD vector), the shared `build_int_op` / `build_float_op`
//! opcode tables, the per-block integer CSE cache, the signed-div and
//! float-div UB guards, and `FpMode` fast-math stamping.

use super::vector_div_guard::emit_vector_div_guard;
use crate::error::CodegenError;
use crate::hir_codegen::numeric::coerce_numeric;
use crate::hir_codegen::ops::const_div;
use crate::hir_codegen::ops::magic_div;
use crate::hir_codegen::optimization::fast_math;
use crate::hir_codegen::ProgramCodegen;
use crate::labels;
use axle_codegen_kernel::{expect_float, expect_int, expect_vector, FnBuilder};
use axle_hir::{ArithOp, HirExpr, HirNodeId, HirType, ScalarSignedness};
use inkwell::values::{BasicValueEnum, FloatMathValue, FloatValue, IntMathValue, IntValue};

/// Whether codegen must emit the div/mod UB guard for a node, or sema
/// proved it dead. `Elide` is set only when the node's `HirNodeId` is in
/// `HirProgram::div_guard_safe` — sema's `hir_analyses::div_guard` proved
/// the divisor `>= 1`, so both the `divisor == 0` and the `INT_MIN / -1`
/// overflow shapes are impossible and the guard is dead on either the
/// signed or the unsigned path.
#[derive(Debug, Clone, Copy)]
pub(in crate::hir_codegen) enum SignedDivGuard {
    /// Emit the runtime guard (the conservative default).
    Emit,
    /// Skip the guard — sema proved the divisor `>= 1`.
    Elide,
}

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
    node_id: HirNodeId,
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
        // Loop-invariant runtime divisor → a hoistable magic-multiply instead
        // of the in-loop hardware `idiv` (the eligibility rules and their
        // rationale live in `magic_div::try_lower`; `None` = keep the `idiv`).
        if let Some(out) =
            magic_div::try_lower(cg, op, lhs, result_ty, signedness, node_id, li, ri)?
        {
            record_int_arith_cache(cg, op, li, ri, out.into());
            return Ok(out.into());
        }
        // Read sema's `div_guard` stamp for this node: `Elide` when the
        // divisor is proven `>= 1` (dead guard), else `Emit`.
        let guard = if cg.hir.div_guard_safe.contains(&node_id) {
            SignedDivGuard::Elide
        } else {
            SignedDivGuard::Emit
        };
        // Both `Div`/`Mod` operands proven `>= 0` by `hir_analyses::range` ⇒
        // the signed and unsigned results coincide, so pick the shorter
        // unsigned magic sequence. Read off the sema-stamped `nonneg_values`
        // map — codegen re-derives nothing (CONV-001); only presence matters
        // here, the recorded interval's bounds are `expr::args`'s concern.
        // `udiv`/`urem` also drop the `INT_MIN / -1` overflow guard for free
        // (see `arith_int`) — but *not* the zero-divisor guard: `>= 0` does
        // not imply `!= 0`, and `udiv x, 0` is as much poison as `sdiv x, 0`.
        let signedness = if matches!(op, ArithOp::Div | ArithOp::Mod)
            && cg.hir.nonneg_values.contains_key(&lhs.id)
            && cg.hir.nonneg_values.contains_key(&rhs.id)
        {
            ScalarSignedness::Unsigned
        } else {
            signedness
        };
        let out = arith_int(cg, op, li, ri, signedness, guard)?;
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

/// Lower an integer arithmetic op with the shared div / rem UB guard.
/// Used by both the standalone `BinaryArith` path and the compound
/// `x /= y` path so they share the same abort shape on a zero divisor
/// and (signed only) `INT_MIN / -1`.
///
/// `signedness` is the sema stamp read off the op node: it selects
/// `sdiv`/`srem` vs `udiv`/`urem` for `Div`/`Mod`, and with it the
/// guard's shape. The zero-divisor clause is emitted on **both** paths —
/// `udiv x, 0` is poison exactly like `sdiv x, 0`. Only the
/// `INT_MIN / -1` overflow clause is signed-specific: `udiv` has no such
/// overflow, so the unsigned guard is the single `r == 0` compare.
///
/// `guard` is the sema-stamped elision witness: `SignedDivGuard::Elide`
/// when `hir_analyses::div_guard` proved the divisor `>= 1`, so the
/// whole guard is dead and skipped — `>= 1` rules out the zero divisor
/// on the unsigned path too. The compound `x /= y` path carries no
/// per-node stamp and always passes `Emit`.
pub(in crate::hir_codegen) fn arith_int<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    op: ArithOp,
    l: IntValue<'ctx>,
    r: IntValue<'ctx>,
    signedness: ScalarSignedness,
    guard: SignedDivGuard,
) -> Result<IntValue<'ctx>, CodegenError> {
    let signed = signedness.is_signed();
    // Constant `/` `%` → an exact multiply/shift sequence instead of the
    // hardware `idiv` the `-O0` backend keeps (it runs no strength
    // reduction). A power-of-two divisor lowers to shifts; any other
    // constant lowers to a magic-multiply. A constant divisor `≠ 0, ±1` is
    // nonzero and not the `INT_MIN / -1` overflow shape, so the path is
    // UB-guard-free (same conclusion as `is_const_signed_div_safe`).
    if matches!(op, ArithOp::Div | ArithOp::Mod) {
        if let Some(out) = const_div::const_int_div_strength_reduce(cg, op, l, r, signed)? {
            return Ok(out);
        }
    }
    if matches!(op, ArithOp::Div | ArithOp::Mod) && matches!(guard, SignedDivGuard::Emit) {
        emit_div_guard(cg, l, r, signedness)?;
    }
    build_int_op(cg.ir(), op, l, r, signed)
}

/// Emit the divisor UB guard for an integer `/` `%` that sema did not
/// prove guard-free, in the shape the operand signedness makes UB:
/// the signed path adds the `INT_MIN / -1` overflow clause to the zero
/// clause, the unsigned path carries the zero clause alone. Either is
/// skipped when the constant-folded operands already rule the shape out
/// — the only witness of non-zero-ness codegen may read besides sema's
/// `div_guard` stamp, since a divisor proven merely `>= 0` can still be
/// `0` at run time.
fn emit_div_guard<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    l: IntValue<'ctx>,
    r: IntValue<'ctx>,
    signedness: ScalarSignedness,
) -> Result<(), CodegenError> {
    if signedness.is_signed() {
        if !const_div::is_const_signed_div_safe(l, r) {
            emit_signed_div_guard(cg, l, r)?;
        }
    } else if !const_div::is_const_unsigned_div_safe(r) {
        emit_unsigned_div_guard(cg, r)?;
    }
    Ok(())
}

/// Emit `if (r == 0) { abort; }` before an unsigned div / rem so LLVM
/// never sees the `udiv x, 0` poison shape. The signed path's
/// `INT_MIN / -1` clause is absent: that overflow does not exist for
/// `udiv`/`urem`, which is the whole win of the unsigned selection —
/// only the necessary compare stays.
fn emit_unsigned_div_guard<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    r: IntValue<'ctx>,
) -> Result<(), CodegenError> {
    use crate::hir_codegen::runtime_call::emit_runtime_guard;
    use inkwell::IntPredicate;

    let zero = r.get_type().const_zero();
    let bad = cg
        .ir()
        .int_compare(IntPredicate::EQ, r, zero, labels::LL_UDIV_GUARD_RZERO)?;
    emit_runtime_guard(
        cg,
        bad,
        labels::LL_UDIV_GUARD_PANIC,
        labels::LL_UDIV_GUARD_OK,
        labels::LL_UDIV_GUARD_ABORT,
        super::guard_msg::UNSIGNED_DIV,
    )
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
    let neg_one = cg.ir().const_all_ones(int_ty);
    let width = int_ty.get_bit_width();
    // INT_MIN as a width-correct constant (sign bit set, rest clear).
    // `const_int_of(int_ty, 0x8000…, false)` works for every supported
    // width and matches LLVM's IntegerType layout. The bit pattern is the
    // shared `HirType::int_min_u64` so the scalar and vector guards agree.
    let int_min = cg
        .ir()
        .const_int_of(int_ty, axle_hir::HirType::int_min_u64(width), false);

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
