//! Arithmetic op lowering: the `arith` dispatcher (scalar int / float and SIMD
//! vector), the shared `build_int_op` / `build_float_op` opcode tables, the
//! per-block integer CSE cache, and `FpMode` fast-math stamping.
//!
//! The div/mod UB guards and the reading of sema's per-node division facts live
//! in [`super::div_guard`].

use axle_hir::{ArithExactness, ArithOp, HirArithBinary, HirType, ScalarSignedness};

use axle_codegen_kernel::caches::SsaIdentity;
use axle_codegen_kernel::downcast;
use axle_codegen_kernel::ir::{Float, FloatOperand, FnBuilder, Int, IntOperand, Value};
use axle_codegen_kernel::widths::{FlaggedOp, IntWrapFlags};

use super::const_div;
use super::div_guard::{self, DivGuardClauses, DivPlan};
use super::magic_div::{self, IntArithNode};
use super::vector_div_guard::emit_vector_div_guard;
use crate::error::CodegenError;
use crate::hir_codegen::numeric::coerce_numeric;
use crate::hir_codegen::optimization::fast_math;
use crate::hir_codegen::{ArithCacheKey, ProgramCodegen};
use crate::labels;

/// An arithmetic operator applied to two already-lowered operands of one shape.
#[derive(Debug, Clone, Copy)]
pub(in crate::hir_codegen) struct ArithOperands<T> {
    /// The operator.
    pub op: ArithOp,
    /// Left operand.
    pub lhs: T,
    /// Right operand.
    pub rhs: T,
}

/// Lowers an arithmetic binary op. Integer `div` / `rem` take their instruction
/// family and guard from [`div_guard::plan`], which reads the facts sema stamped
/// on this node.
///
/// Each operand is coerced to `result_ty` first: for `1_i32 + 2_i64` sema widens
/// the node to `I64` while the LHS lowers as `i32`, and the mismatched widths
/// would be invalid IR.
pub(in crate::hir_codegen) fn arith<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    b: &HirArithBinary,
    result_ty: &HirType,
) -> Result<Value<'ctx>, CodegenError> {
    let op = b.op;
    let l = cg.lower_expr(&b.lhs)?;
    let r = cg.lower_expr(&b.rhs)?;
    // Both operands are already the same `<lanes x elem>` shape per sema's
    // `promote_numeric`, and the lane type carries the signedness.
    if let HirType::Vec { elem, .. } = result_ty {
        let operands = ArithOperands { op, lhs: l, rhs: r };
        return arith_vector(cg, operands, elem.scalar_signedness());
    }
    let l = coerce_numeric(cg, l, &b.lhs.ty, result_ty)?;
    let r = coerce_numeric(cg, r, &b.rhs.ty, result_ty)?;
    if result_ty.is_float() {
        let lf = downcast::expect_float(l, "float result type coerces the LHS to a float")?;
        let rf = downcast::expect_float(r, "float result type coerces the RHS to a float")?;
        let operands = ArithOperands {
            op,
            lhs: lf,
            rhs: rf,
        };
        Ok(arith_float_planned(cg, operands, div_guard::float_clauses(b))?.into())
    } else {
        let li = downcast::expect_int(l, "non-float arithmetic coerces the LHS to an int")?;
        let ri = downcast::expect_int(r, "non-float arithmetic coerces the RHS to an int")?;
        let node = IntArithNode {
            node: b,
            result_ty,
            operands: ArithOperands {
                op,
                lhs: li,
                rhs: ri,
            },
        };
        arith_int_node(cg, node)
    }
}

/// Lowers an integer arithmetic node, reusing an identical instruction emitted
/// earlier in the block when the operator is a function of its SSA operands alone.
fn arith_int_node<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    node: IntArithNode<'_, 'ctx>,
) -> Result<Value<'ctx>, CodegenError> {
    let cacheable = is_determined_by_operands(node.node);
    if cacheable {
        if let Some(hit) = lookup_int_arith_cache(cg, node.operands) {
            return Ok(hit);
        }
    }
    let out = lower_int_node(cg, node)?;
    if cacheable {
        record_int_arith_cache(cg, node.operands, out);
    }
    Ok(out)
}

/// Whether two nodes with the same operator and SSA operands emit the same
/// instruction.
///
/// The cache key holds no signedness, wrap flag or guard plan, so it can only
/// stand for an instruction that has none: a wrapping `+` `-` `*` is
/// two's-complement whatever the signedness. A `/` `%` picks `sdiv` or `udiv`
/// per node, and a flagged `+` `-` carries `nsw`/`nuw` its twin lacks, so a
/// reuse across them answers the wrong value or poison.
fn is_determined_by_operands(b: &HirArithBinary) -> bool {
    match b.op {
        ArithOp::Div | ArithOp::Mod => false,
        ArithOp::Add | ArithOp::Sub => matches!(b.exactness, ArithExactness::Wrapping),
        ArithOp::Mul => true,
    }
}

/// The instruction an integer node lowers to, cache aside.
fn lower_int_node<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    node: IntArithNode<'_, 'ctx>,
) -> Result<Value<'ctx>, CodegenError> {
    let IntArithNode {
        node: b, operands, ..
    } = node;
    if let Some((flagged, flags)) = exact_op(b) {
        let out = cg.ir().int_arith_flags(
            flagged,
            operands.lhs,
            operands.rhs,
            flags,
            label_of(flagged),
        )?;
        return Ok(out.into());
    }
    // A loop-invariant runtime divisor becomes a hoistable magic-multiply
    // (`magic_div::try_lower` owns the eligibility; `None` keeps the `idiv`).
    if let Some(out) = magic_div::try_lower(cg, node)? {
        return Ok(out.into());
    }
    Ok(arith_int(cg, operands, div_guard::plan(b))?.into())
}

/// The flagged form of `b` and the flags sema proved for it ([`ArithExactness`]);
/// `None` keeps the language's wrapping instruction.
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

/// Emits the float instruction for a scalar `Float` or a `<N x f>` `Vector`
/// operand. The op→builder table lives here alone, so the scalar and vector
/// float paths cannot drift to a different opcode or label for one `ArithOp`.
/// Bare opcode only: the divisor-zero guard and the `FpMode` stamp are the
/// caller's.
fn build_float_op<'ctx, T: FloatOperand<'ctx>>(
    fb: FnBuilder<'ctx, '_>,
    operands: ArithOperands<T>,
) -> Result<T, CodegenError> {
    let ArithOperands { op, lhs: l, rhs: r } = operands;
    Ok(match op {
        ArithOp::Add => fb.float_add(l, r, labels::LL_FADD)?,
        ArithOp::Sub => fb.float_sub(l, r, labels::LL_FSUB)?,
        ArithOp::Mul => fb.float_mul(l, r, labels::LL_FMUL)?,
        ArithOp::Div => fb.float_div(l, r, labels::LL_FDIV)?,
        ArithOp::Mod => fb.float_rem(l, r, labels::LL_FREM)?,
    })
}

/// Emits the integer instruction for a scalar `Int` or a `<N x i>` `Vector`
/// operand; the one op→builder table of the scalar and vector integer paths.
/// `signedness` picks `sdiv`/`srem` vs `udiv`/`urem`; the divisor guard is the
/// caller's.
fn build_int_op<'ctx, T: IntOperand<'ctx>>(
    fb: FnBuilder<'ctx, '_>,
    operands: ArithOperands<T>,
    signedness: ScalarSignedness,
) -> Result<T, CodegenError> {
    let ArithOperands { op, lhs: l, rhs: r } = operands;
    let signed = signedness.is_signed();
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

/// Elementwise arith on `<lanes x elem>` values, through the shared float / int
/// tables. Float lanes take the same `FpMode` stamp as the scalar path, or a
/// vectorised main loop and its scalar tail would carry different fast-math
/// flags on the same `fadd`.
///
/// The per-block integer CSE cache is skipped: its key is an `Int<'ctx>`.
pub(in crate::hir_codegen) fn arith_vector<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    operands: ArithOperands<Value<'ctx>>,
    signedness: ScalarSignedness,
) -> Result<Value<'ctx>, CodegenError> {
    let lv = downcast::expect_vector(
        operands.lhs,
        "Vec result type lowers the LHS to a SIMD vector",
    )?;
    let rv = downcast::expect_vector(
        operands.rhs,
        "Vec result type lowers the RHS to a SIMD vector",
    )?;
    let lanes = ArithOperands {
        op: operands.op,
        lhs: lv,
        rhs: rv,
    };
    // The scalar guards' UB shapes lane-wise: a zero divisor (poison for
    // `sdiv`/`udiv`, `±Inf` for `fdiv`) and, for signed lanes, `INT_MIN / -1`.
    if matches!(operands.op, ArithOp::Div | ArithOp::Mod) {
        emit_vector_div_guard(cg, lanes, signedness)?;
    }
    if lv.repr().element().as_float().is_some() {
        let out = build_float_op(cg.ir(), lanes)?;
        if let Some(inst) = out.instruction() {
            fast_math::apply_to_instruction(inst, cg.current_fp_mode());
        }
        Ok(out.into())
    } else {
        Ok(build_int_op(cg.ir(), lanes, signedness)?.into())
    }
}

/// The value emitted earlier in this block for the same `(op, lhs, rhs)` triple,
/// if any.
fn lookup_int_arith_cache<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    operands: ArithOperands<Int<'ctx>>,
) -> Option<Value<'ctx>> {
    cg.cached_arith(arith_cache_key(operands))
}

/// Records `result` under its `(op, lhs, rhs)` key for the rest of the block.
fn record_int_arith_cache<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    operands: ArithOperands<Int<'ctx>>,
    result: Value<'ctx>,
) {
    cg.record_arith(arith_cache_key(operands), result);
}

/// The cache key of `(op, lhs, rhs)`: the op tag is [`std::mem::discriminant`]
/// (see [`crate::hir_codegen::ArithCacheKey`]), so a new `ArithOp` variant gets a
/// distinct tag automatically, and the operands are keyed by SSA identity.
fn arith_cache_key(operands: ArithOperands<Int<'_>>) -> ArithCacheKey {
    ArithCacheKey::for_op(operands.op, operands.lhs.ssa_id(), operands.rhs.ssa_id())
}

/// Lowers an integer arithmetic op with the shared div / rem UB guard, used by
/// the stand-alone arithmetic path and the compound `x /= y` path so both abort
/// alike on a zero divisor and, for signed, `INT_MIN / -1`.
///
/// `plan.signedness` selects `sdiv`/`srem` vs `udiv`/`urem` and with it the
/// guard's shape. The zero-divisor clause is emitted on **both**, since `udiv x,
/// 0` is poison like `sdiv x, 0`; only the `INT_MIN / -1` clause is signed, so
/// the unsigned guard is the single `r == 0` compare.
///
/// `plan.clauses` is the elision witness [`div_guard::plan`] reads off the node.
/// The compound path has no node to carry facts and always passes `Full`.
pub(in crate::hir_codegen) fn arith_int<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    operands: ArithOperands<Int<'ctx>>,
    plan: DivPlan,
) -> Result<Int<'ctx>, CodegenError> {
    if !matches!(operands.op, ArithOp::Div | ArithOp::Mod) {
        return build_int_op(cg.ir(), operands, plan.signedness);
    }
    // A constant divisor becomes shifts (power of two) or a magic-multiply
    // instead of the `idiv` the `-O0` backend keeps; one other than 0 and ±1
    // needs no guard.
    if let Some(out) = const_div::const_int_div_strength_reduce(cg, operands, plan.signedness)? {
        return Ok(out);
    }
    div_guard::emit_div_guard(cg, operands, plan)?;
    build_int_op(cg.ir(), operands, plan.signedness)
}

/// Lowers a float arithmetic op with the shared divisor-zero guard, used by the
/// stand-alone path and the compound `x /= y` path (`assign::apply_arith_op`) so
/// both abort on a runtime `f / 0.0` instead of producing `±Inf` / `NaN`. A
/// literal-zero divisor is already rejected by sema (E0019), so the guard only
/// fires for a non-literal divisor that turns out to be zero.
///
/// The compound path has no node to carry sema's plan and always keeps the
/// guard; [`arith_float_planned`] reads one.
pub(in crate::hir_codegen) fn arith_float<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    operands: ArithOperands<Float<'ctx>>,
) -> Result<Float<'ctx>, CodegenError> {
    arith_float_planned(cg, operands, DivGuardClauses::Full)
}

/// [`arith_float`] under the guard decision of the node's stamped plan
/// ([`div_guard::float_clauses`]); `Elided` drops the divisor-zero compare when
/// sema proved the divisor is not `±0.0`.
fn arith_float_planned<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    operands: ArithOperands<Float<'ctx>>,
    clauses: DivGuardClauses,
) -> Result<Float<'ctx>, CodegenError> {
    if matches!(operands.op, ArithOp::Div | ArithOp::Mod)
        && clauses.is_emitted()
        && !div_guard::is_const_nonzero_float(operands.rhs)
    {
        div_guard::emit_float_div_guard(cg, operands.rhs)?;
    }
    let result = build_float_op(cg.ir(), operands)?;
    fast_math::apply_to_float(result, cg.current_fp_mode());
    Ok(result)
}
