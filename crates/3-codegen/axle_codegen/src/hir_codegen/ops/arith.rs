//! Arithmetic op lowering: the `arith` dispatcher (scalar int / float
//! and SIMD vector), the shared `build_int_op` / `build_float_op`
//! opcode tables, the per-block integer CSE cache, and `FpMode`
//! fast-math stamping.
//!
//! The div/mod UB guards and the reading of sema's per-node division
//! facts live next door in [`super::div_guard`].

use axle_hir::{ArithExactness, ArithOp, HirArithBinary, HirType, ScalarSignedness};

use axle_codegen_kernel::caches::SsaIdentity;
use axle_codegen_kernel::downcast;
use axle_codegen_kernel::ir::{Float, FloatOperand, FnBuilder, Int, IntOperand, Value};
use axle_codegen_kernel::widths::{FlaggedOp, IntWrapFlags};

use super::div_guard::{self, SignedDivGuard};
use super::vector_div_guard::emit_vector_div_guard;
use crate::error::CodegenError;
use crate::hir_codegen::numeric::coerce_numeric;
use crate::hir_codegen::ops::{const_div, magic_div};
use crate::hir_codegen::optimization::fast_math;
use crate::hir_codegen::{ArithCacheKey, ProgramCodegen};
use crate::labels;

/// Lower an arithmetic binary op. Dispatches on whether both operands
/// are floats; integer `div` / `rem` take their instruction family and
/// their guard from [`div_guard::plan`], which reads the facts sema
/// stamped on this very node.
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
    b: &HirArithBinary,
    result_ty: &HirType,
) -> Result<Value<'ctx>, CodegenError> {
    let op = b.op;
    let l = cg.lower_expr(&b.lhs)?;
    let r = cg.lower_expr(&b.rhs)?;
    // SIMD vector arithmetic: both operands are already the same `<lanes x elem>`
    // shape per sema's `promote_numeric`, so the kernel routes vector
    // add/sub/mul/div through the same doors a scalar takes. The lane type carries
    // the signedness — one producer for both.
    if let HirType::Vec { elem, .. } = result_ty {
        return arith_vector(cg, op, l, r, elem.scalar_signedness());
    }
    let l = coerce_numeric(cg, l, &b.lhs.ty, result_ty)?;
    let r = coerce_numeric(cg, r, &b.rhs.ty, result_ty)?;
    if result_ty.is_float() {
        let lf = downcast::expect_float(l, "float result type coerces the LHS to a float")?;
        let rf = downcast::expect_float(r, "float result type coerces the RHS to a float")?;
        let guard = div_guard::float_guard(b);
        Ok(arith_float_planned(cg, op, lf, rf, guard)?.into())
    } else {
        let li = downcast::expect_int(l, "non-float arithmetic coerces the LHS to an int")?;
        let ri = downcast::expect_int(r, "non-float arithmetic coerces the RHS to an int")?;
        if let Some(hit) = lookup_int_arith_cache(cg, op, li, ri) {
            return Ok(hit);
        }
        if let Some((flagged, flags)) = exact_op(b) {
            let out = cg
                .ir()
                .int_arith_flags(flagged, li, ri, flags, label_of(flagged))?;
            record_int_arith_cache(cg, op, li, ri, out.into());
            return Ok(out.into());
        }
        // Loop-invariant runtime divisor → a hoistable magic-multiply instead
        // of the in-loop hardware `idiv` (the eligibility rules and their
        // rationale live in `magic_div::try_lower`; `None` = keep the `idiv`).
        if let Some(out) = magic_div::try_lower(cg, b, result_ty, li, ri)? {
            record_int_arith_cache(cg, op, li, ri, out.into());
            return Ok(out.into());
        }
        let plan = div_guard::plan(b);
        let out = arith_int(cg, op, li, ri, plan.signedness, plan.guard)?;
        record_int_arith_cache(cg, op, li, ri, out.into());
        Ok(out.into())
    }
}

/// The flagged form of `b` and the flags sema proved for it
/// ([`ArithExactness`]); `None` keeps the wrapping instruction the language
/// defines.
fn exact_op(b: &HirArithBinary) -> Option<(FlaggedOp, IntWrapFlags)> {
    let flags = match b.exactness {
        ArithExactness::Wrapping => return None,
        ArithExactness::NoSignedWrap => IntWrapFlags::NSW,
        ArithExactness::NoWrap => IntWrapFlags::NSW_NUW,
    };
    let op = match b.op {
        ArithOp::Add => FlaggedOp::Add,
        ArithOp::Sub => FlaggedOp::Sub,
        ArithOp::Mul | ArithOp::Div | ArithOp::Mod => return None,
    };
    Some((op, flags))
}

/// The label of `op`'s integer instruction.
fn label_of(op: FlaggedOp) -> &'static str {
    match op {
        FlaggedOp::Add => labels::LL_ADD,
        FlaggedOp::Sub => labels::LL_SUB,
    }
}

/// Emit the `op` float instruction for any float operand — a scalar
/// `Float` or a `<N x f>` `Vector`. The op→builder
/// table lives here alone, so the scalar (`arith_float`) and vector
/// (`arith_vector`) float paths can never drift to a different opcode
/// or label for the same `ArithOp`. This is the bare opcode only: the
/// divisor-zero guard and the `FpMode` fast-math stamp stay the
/// caller's job.
fn build_float_op<'ctx, T: FloatOperand<'ctx>>(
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

/// Emit the `op` integer instruction for any integer operand — a scalar
/// `Int` or a `<N x i>` `Vector`. Single home for the
/// op→builder table shared by the scalar (`arith_int`) and vector
/// (`arith_vector`) integer paths. `signed` picks `sdiv`/`srem` vs
/// `udiv`/`urem` for div / rem (scalars are always signed; only the
/// unsigned vector lanes pass `false`); the divisor guard is the
/// caller's job.
fn build_int_op<'ctx, T: IntOperand<'ctx>>(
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
/// shared float / int arithmetic tables, which take a vector operand where
/// they take a scalar one. Float-lane results take the same `FpMode`
/// stamp as the scalar path, or a vectorised main loop and its scalar
/// tail would carry different fast-math flags on the same `fadd`.
///
/// The per-block integer-arith CSE cache is intentionally skipped: its
/// key shape is `Int<'ctx>`, vectors come in as `Vector<'ctx>`. The
/// miss is rare (vector arith rarely sits in scalar idiom hot spots).
pub(in crate::hir_codegen) fn arith_vector<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    op: ArithOp,
    l: Value<'ctx>,
    r: Value<'ctx>,
    signedness: ScalarSignedness,
) -> Result<Value<'ctx>, CodegenError> {
    // Read the same way [`arith_int`] reads it: the lane's signedness arrives
    // as the fact sema stamped, and becomes a `bool` once, here, for the
    // opcode tables below. A caller that had to flatten it first would be a
    // caller that could flatten the wrong operand's.
    let signed = signedness.is_signed();
    let lv = downcast::expect_vector(l, "Vec result type lowers the LHS to a SIMD vector")?;
    let rv = downcast::expect_vector(r, "Vec result type lowers the RHS to a SIMD vector")?;
    // Same UB shapes as the scalar guards, lifted lane-wise: a zero divisor lane
    // (poison for `sdiv`/`udiv`, `±Inf` for `fdiv`), plus — signed integer lanes
    // only — the `INT_MIN / -1` lane. Abort before the op, as scalar `/` `%` do.
    if matches!(op, ArithOp::Div | ArithOp::Mod) {
        emit_vector_div_guard(cg, lv, rv, signedness)?;
    }
    if lv.repr().element().as_float().is_some() {
        let out = build_float_op(cg.ir(), op, lv, rv)?;
        if let Some(inst) = out.instruction() {
            fast_math::apply_to_instruction(inst, cg.current_fp_mode());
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
    lhs: Int<'ctx>,
    rhs: Int<'ctx>,
) -> Option<Value<'ctx>> {
    cg.cached_arith(arith_cache_key(op, lhs, rhs))
}

/// Insert `result` into the per-block integer-arith cache under
/// the `(op, lhs, rhs)` key, so a subsequent identical triple in
/// the same block reuses the SSA value.
fn record_int_arith_cache<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    op: ArithOp,
    lhs: Int<'ctx>,
    rhs: Int<'ctx>,
    result: Value<'ctx>,
) {
    cg.record_arith(arith_cache_key(op, lhs, rhs), result);
}

/// Build the cache key from `(op, lhs, rhs)`. The op tag comes from
/// [`std::mem::discriminant`] (see [`crate::hir_codegen::ArithCacheKey`])
/// so a new `ArithOp` variant gets a distinct tag automatically; the
/// operand keys are SSA pointer-identity (`LLVMValueRef as u64`).
fn arith_cache_key<'ctx>(op: ArithOp, lhs: Int<'ctx>, rhs: Int<'ctx>) -> ArithCacheKey {
    ArithCacheKey::for_op(op, lhs.ssa_id(), rhs.ssa_id())
}

/// Lower an integer arithmetic op with the shared div / rem UB guard.
/// Used by both the standalone `BinaryArith` path and the compound
/// `x /= y` path so they share the same abort shape on a zero divisor
/// and (signed only) `INT_MIN / -1`.
///
/// `signedness` selects `sdiv`/`srem` vs `udiv`/`urem` for `Div`/`Mod`,
/// and with it the guard's shape. The zero-divisor clause is emitted on
/// **both** paths — `udiv x, 0` is poison exactly like `sdiv x, 0`. Only
/// the `INT_MIN / -1` overflow clause is signed-specific: `udiv` has no
/// such overflow, so the unsigned guard is the single `r == 0` compare.
///
/// `guard` is the elision witness read off the node by
/// [`div_guard::plan`]. The compound `x /= y` path has no arithmetic node
/// of its own to carry facts, so it always passes `Emit`.
pub(in crate::hir_codegen) fn arith_int<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    op: ArithOp,
    l: Int<'ctx>,
    r: Int<'ctx>,
    signedness: ScalarSignedness,
    guard: SignedDivGuard,
) -> Result<Int<'ctx>, CodegenError> {
    let signed = signedness.is_signed();
    // Constant `/` `%` → an exact multiply/shift sequence, not the hardware
    // `idiv` the `-O0` backend keeps: a power-of-two divisor becomes shifts, any
    // other a magic-multiply. A divisor ≠ 0, ±1 needs no guard.
    if matches!(op, ArithOp::Div | ArithOp::Mod) {
        if let Some(out) = const_div::const_int_div_strength_reduce(cg, op, l, r, signed)? {
            return Ok(out);
        }
    }
    if matches!(op, ArithOp::Div | ArithOp::Mod) && matches!(guard, SignedDivGuard::Emit) {
        div_guard::emit_div_guard(cg, l, r, signedness)?;
    }
    build_int_op(cg.ir(), op, l, r, signed)
}

/// Lower a float arithmetic op with the shared divisor-zero guard.
/// Used by both the standalone `BinaryArith` path and the compound
/// `x /= y` path (`assign::apply_arith_op`) so both abort on a
/// runtime `f / 0.0` / `f % 0.0` instead of silently producing
/// `±Inf` / `NaN`. A literal-zero divisor is already rejected at sema
/// (`binary::arith::is_literal_zero`, E0019), so the runtime guard
/// only fires for a non-literal divisor that turns out to be zero.
///
/// The compound path has no arithmetic node to carry sema's plan, so it always
/// keeps the guard; [`arith_float_planned`] is the form that reads one.
pub(in crate::hir_codegen) fn arith_float<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    op: ArithOp,
    l: Float<'ctx>,
    r: Float<'ctx>,
) -> Result<Float<'ctx>, CodegenError> {
    arith_float_planned(cg, op, l, r, SignedDivGuard::Emit)
}

/// [`arith_float`] under the guard decision read off the node's stamped plan
/// ([`div_guard::float_guard`]). `Elide` drops the divisor-zero compare when sema
/// proved the divisor is not `±0.0`.
fn arith_float_planned<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    op: ArithOp,
    l: Float<'ctx>,
    r: Float<'ctx>,
    guard: SignedDivGuard,
) -> Result<Float<'ctx>, CodegenError> {
    if matches!(op, ArithOp::Div | ArithOp::Mod)
        && matches!(guard, SignedDivGuard::Emit)
        && !div_guard::is_const_nonzero_float(r)
    {
        div_guard::emit_float_div_guard(cg, r)?;
    }
    let result = build_float_op(cg.ir(), op, l, r)?;
    // Stamp the function's FpMode flag bundle on the freshly-built
    // float instruction.
    fast_math::apply_to_float(result, cg.current_fp_mode());
    Ok(result)
}
