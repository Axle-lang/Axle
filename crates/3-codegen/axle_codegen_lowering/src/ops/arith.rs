//! Arithmetic op lowering: the [`arith()`] dispatcher (scalar int / float and
//! SIMD vector), the shared [`build_int_op`] / [`build_float_op`] opcode
//! tables, the per-block integer CSE cache, `FpMode` fast-math stamping, and
//! the one door to the `nsw` / `nuw` flags that a binary node, a compound
//! assignment, an increment and a shift all read sema's claim through.
//!
//! The integer div/mod UB guards and the reading of sema's per-node division
//! facts live in [`super::div_guard`]; float division has no guard.

use axle_hir_core::ops::ArithOp;
use axle_hir_core::ty::{HirType, ScalarSignedness};
use axle_hir_core::verdict::{ArithOverflow, PlainOverflow};

use axle_hir::expr::HirArithBinary;

use axle_codegen_llvm_kernel::downcast;
use axle_codegen_llvm_kernel::ir::{
    Float, FloatOperand, FnBuilder, Int, IntOperand, SsaIdentity, Value, Vector,
};

use super::const_div;
use super::div_guard::{self, DivPlan};
use super::magic_div::{self, IntArithNode};
use super::overflow::{self, CheckedOp, IntOperands, OverflowPlan};
use super::vector_div_guard::emit_vector_div_guard;
use crate::ctx::ArithCacheKey;
use crate::error::{internal_err, msg, CodegenError};
use crate::numeric::coerce_numeric;
use crate::optimization::fast_math;
use crate::{labels, nullable, ProgramCodegen};

/// An arithmetic operator applied to two already-lowered operands of one shape.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ArithOperands<T> {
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
pub(crate) fn arith<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    b: &HirArithBinary,
    result_ty: &HirType,
) -> Result<Value<'ctx>, CodegenError> {
    let op = b.op;

    // The node's own type is `T | null` here; the operands live at `unified_ty`.
    if matches!(b.exactness.meaning, ArithOverflow::Reported) {
        return arith_reported(cg, b, result_ty);
    }

    let l = cg.lower_expr(&b.lhs)?;
    let r = cg.lower_expr(&b.rhs)?;

    // Both operands are already the same `<lanes x elem>` shape per sema's
    // `promote_numeric`, and the lane type carries the signedness.
    if let HirType::Vec { elem, .. } = result_ty {
        let operands = ArithOperands { op, lhs: l, rhs: r };
        let plan = DivPlan {
            clauses: div_guard::stamped_clauses(b),
            signedness: elem.scalar_signedness(),
        };

        return arith_vector(cg, operands, plan);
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

        Ok(arith_float(cg, operands)?.into())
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

/// Lowers `checkedAdd` / `checkedSub` / `checkedMul`: the operands coerce to the
/// operation's own integer type and the result is the `T | null` pair, absent
/// when the exact result did not fit.
fn arith_reported<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    b: &HirArithBinary,
    result_ty: &HirType,
) -> Result<Value<'ctx>, CodegenError> {
    let operand_ty = &b.unified_ty;
    let l = cg.lower_expr(&b.lhs)?;
    let r = cg.lower_expr(&b.rhs)?;
    let l = coerce_numeric(cg, l, &b.lhs.ty, operand_ty)?;
    let r = coerce_numeric(cg, r, &b.rhs.ty, operand_ty)?;
    let lhs = downcast::expect_int(l, "a reporting integer operation coerces the LHS to an int")?;
    let rhs = downcast::expect_int(r, "a reporting integer operation coerces the RHS to an int")?;
    let op =
        CheckedOp::of(b.op).ok_or_else(|| internal_err(msg::REPORTED_ARITH_NEEDS_ADD_SUB_MUL))?;
    let plan = OverflowPlan {
        op,
        safety: b.exactness,
        signedness: b.signedness,
    };

    let (value, fits) = overflow::lower_reported(cg, plan, IntOperands { lhs, rhs })?;
    nullable::present_when(cg, result_ty, fits, value.into())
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
/// The cache key is `(op, lhs, rhs)`: no signedness, overflow meaning or guard
/// plan, so only an instruction with no guard and no per-node opcode choice may
/// share it. A wrapping `+` `-` `*` is two's-complement whatever the
/// signedness. A `/` `%` picks `sdiv` or `udiv` per node; a checked, saturating
/// or reporting operation emits an instruction (or a guard) its wrapping twin
/// lacks, and a reuse across them answers the wrong value or a missing trap.
///
/// An exact operation the engine proved in range may carry `nsw` / `nuw` while
/// a wrapping twin carries none, and the two still share an entry: the flags
/// are a claim about the operand values, and one SSA value pair is one pair of
/// runtime values in a block, so what held at the first node holds at the
/// second. It cannot trap, and the same operands cannot leave the window at a
/// second node when they did not at the first. A checked one stays per site, so
/// each keeps its own guard.
fn is_determined_by_operands(b: &HirArithBinary) -> bool {
    match b.op {
        ArithOp::Div | ArithOp::Mod => false,
        ArithOp::Add | ArithOp::Sub | ArithOp::Mul => match b.exactness.meaning {
            ArithOverflow::Wrapping => true,
            ArithOverflow::Exact => match ArithOverflow::PLAIN_OPERATOR {
                PlainOverflow::Wraps => true,
                PlainOverflow::Traps => b.exactness.is_proven_exact(),
            },
            ArithOverflow::Saturating | ArithOverflow::Reported => false,
        },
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

    if let Some(op) = CheckedOp::of(b.op) {
        let plan = OverflowPlan {
            op,
            safety: b.exactness,
            signedness: b.signedness,
        };

        let checked = IntOperands {
            lhs: operands.lhs,
            rhs: operands.rhs,
        };

        return Ok(overflow::lower_int(cg, plan, checked)?.into());
    }

    // A loop-invariant runtime divisor becomes a hoistable magic-multiply
    // (`magic_div::try_lower` owns the eligibility; `None` keeps the `idiv`).
    if let Some(out) = magic_div::try_lower(cg, node)? {
        return Ok(out.into());
    }

    Ok(arith_int(cg, operands, div_guard::plan(b))?.into())
}

/// Emits the float instruction for a scalar `Float` or a `<N x f>` `Vector`
/// operand. The op→builder table lives here alone, so the scalar and vector
/// float paths cannot drift to a different opcode or label for one `ArithOp`.
/// Bare opcode only: the `FpMode` stamp is the caller's.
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
///
/// `plan.signedness` is the lane type's; `plan.clauses` is the elision witness
/// [`div_guard::stamped_clauses`] reads off the node, and the compound path,
/// which has no node to carry one, passes `Full`.
pub(crate) fn arith_vector<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    operands: ArithOperands<Value<'ctx>>,
    plan: DivPlan,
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

    let is_float = lv.repr().element().as_float().is_some();
    if is_float {
        return arith_float_lanes(cg, lanes);
    }

    arith_int_lanes(cg, lanes, plan)
}

/// Float lanes follow IEEE-754: a zero divisor is `±Inf` / `NaN`, not a trap, so
/// no guard is emitted.
fn arith_float_lanes<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    lanes: ArithOperands<Vector<'ctx>>,
) -> Result<Value<'ctx>, CodegenError> {
    let out = build_float_op(cg.ir(), lanes)?;

    if let Some(inst) = out.instruction() {
        fast_math::apply_to_instruction(inst, cg.current_fp_mode());
    }

    Ok(out.into())
}

/// Integer lanes get the scalar guards' UB shapes lane-wise: a zero divisor
/// (poison for `sdiv`/`udiv`) and, for signed lanes, `INT_MIN / -1`, unless
/// sema proved every lane's divisor `>= 1` (`DivGuardClauses::Elided`).
fn arith_int_lanes<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    lanes: ArithOperands<Vector<'ctx>>,
    plan: DivPlan,
) -> Result<Value<'ctx>, CodegenError> {
    let divides = matches!(lanes.op, ArithOp::Div | ArithOp::Mod);

    if divides && plan.clauses.is_emitted() {
        emit_vector_div_guard(cg, lanes, plan.signedness)?;
    }

    Ok(build_int_op(cg.ir(), lanes, plan.signedness)?.into())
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
/// (see [`crate::ctx::ArithCacheKey`]), so a new [`ArithOp`] variant
/// gets a distinct tag automatically, and the operands are keyed by SSA
/// identity.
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
pub(crate) fn arith_int<'ctx, 'hir>(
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

/// Lowers a float arithmetic op, used by the stand-alone path and the compound
/// `x /= y` path (`assign::apply_arith_op`). Float `/` and `%` follow IEEE-754:
/// a zero divisor yields `±Inf` or `NaN`, so there is no guard to emit.
pub(crate) fn arith_float<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    operands: ArithOperands<Float<'ctx>>,
) -> Result<Float<'ctx>, CodegenError> {
    let result = build_float_op(cg.ir(), operands)?;
    fast_math::apply_to_float(result, cg.current_fp_mode());
    Ok(result)
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, ParamId};
    use axle_hir_core::stamp::{PassId, Reason, Stamped};
    use axle_hir_core::verdict::{
        ArithFit, ArithOverflow, DivGuard, FpMode, OverflowSafety, PlainOverflow,
    };

    use axle_hir::expr::{HirExpr, HirExprKind};
    use axle_hir::program::{HirParameter, HirProgram};
    use axle_hir::stmt::{HirStmt, HirStmtKind};

    use axle_codegen_llvm_kernel::ir::Context;

    use super::*;
    use crate::compile_hir_to_module;
    use crate::ops::overflow::assert_unproven_plain;
    use crate::test_support::fn_from_stmts;

    /// Lane count of the four-lane fixtures.
    const LANES: u32 = 4;
    /// Lane count of the two-lane float fixture.
    const PAIR_LANES: u32 = 2;

    fn param(ty: &HirType, index: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            ty.clone(),
            HirExprKind::Param(ParamId::new(index)),
        )
    }

    /// What a fixture's integer node says about its overflow: the operation
    /// wraps, saturates, keeps its check, or sema proved it stays inside its
    /// window (lowered to the flag the node's signedness reads).
    #[derive(Clone, Copy)]
    enum OverflowClaim {
        Wrapping,
        Saturating,
        /// An exact operation no analysis reached: it keeps its check.
        Unproven,
        Proven,
    }

    impl OverflowClaim {
        fn safety(self) -> OverflowSafety {
            match self {
                OverflowClaim::Wrapping => OverflowSafety::of(ArithOverflow::Wrapping),
                OverflowClaim::Saturating => OverflowSafety::of(ArithOverflow::Saturating),
                OverflowClaim::Unproven => OverflowSafety::of(ArithOverflow::Exact),
                OverflowClaim::Proven => OverflowSafety {
                    meaning: ArithOverflow::Exact,
                    fit: Stamped::new(
                        ArithFit::Proven,
                        PassId::ArithFit,
                        Reason::OperandsFitTheWindow,
                    ),
                },
            }
        }
    }

    fn binop(
        ty: &HirType,
        op: ArithOp,
        exactness: OverflowClaim,
        lhs: HirExpr,
        rhs: HirExpr,
    ) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            ty.clone(),
            HirExprKind::ArithBinary(HirArithBinary {
                div: Default::default(),
                signedness: ScalarSignedness::Signed,
                op,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
                unified_ty: ty.clone(),
                exactness: exactness.safety(),
            }),
        )
    }

    /// Compiles `fn probe(p0 : …, …) : ty { return expr; }` under `fp`, verifies it,
    /// and answers the IR text.
    fn probe_ir(ty: &HirType, param_tys: &[HirType], expr: HirExpr, fp: FpMode) -> String {
        let ctx = Context::new();
        let mut f = fn_from_stmts(
            "probe",
            ty.clone(),
            vec![HirStmt::new(HirStmtKind::Return(Some(expr)), Span::dummy())],
        );
        f.fp_mode = fp;
        for (i, param_ty) in param_tys.iter().enumerate() {
            f.params.push(HirParameter {
                id: ParamId::new(i as u32),
                name: format!("p{i}"),
                ty: param_ty.clone(),
                ..Default::default()
            });
        }
        let mut hir = HirProgram::new();
        hir.push_function(f);
        let module = compile_hir_to_module(&hir, &ctx, "t").unwrap();
        module.verify().unwrap();
        module.ir_text()
    }

    /// How many instructions read `opcode` (flags included) over a `ty` operand. The
    /// spaces around the opcode keep `add` from matching inside `%add` labels.
    fn count_op_on(ir: &str, opcode: &str, ty: &str) -> usize {
        ir.lines()
            .filter(|line| line.contains(&format!(" {opcode} ")) && line.contains(ty))
            .count()
    }

    #[test]
    fn test_arith_float_ops_emit_their_own_opcode_on_doubles() {
        let f64_ty = HirType::F64;
        let cases = [
            (ArithOp::Add, "fadd"),
            (ArithOp::Sub, "fsub"),
            (ArithOp::Mul, "fmul"),
            (ArithOp::Div, "fdiv"),
            (ArithOp::Mod, "frem"),
        ];
        for (op, opcode) in cases {
            let expr = binop(
                &f64_ty,
                op,
                OverflowClaim::Wrapping,
                param(&f64_ty, 0),
                param(&f64_ty, 1),
            );
            let ir = probe_ir(
                &f64_ty,
                &[f64_ty.clone(), f64_ty.clone()],
                expr,
                FpMode::Strict,
            );
            assert_eq!(
                count_op_on(&ir, opcode, "double"),
                1,
                "`{opcode}` must answer the float op once; IR was:\n{ir}"
            );
        }
    }

    /// A float zero divisor is `±Inf` or `NaN` under IEEE-754, so no guard may trap it.
    #[test]
    fn test_arith_float_div_emits_no_zero_divisor_guard() {
        let f64_ty = HirType::F64;
        let expr = binop(
            &f64_ty,
            ArithOp::Div,
            OverflowClaim::Wrapping,
            param(&f64_ty, 0),
            param(&f64_ty, 1),
        );
        let ir = probe_ir(
            &f64_ty,
            &[f64_ty.clone(), f64_ty.clone()],
            expr,
            FpMode::Strict,
        );
        assert_eq!(count_op_on(&ir, "fdiv", "double"), 1, "IR was:\n{ir}");
        assert!(
            !ir.contains("guard"),
            "a float division must not carry an integer UB guard:\n{ir}"
        );
    }

    /// Under `FpMode::Fast` the float multiply carries every relaxation flag, so the
    /// `FpMode` stamp reaches the instruction and not only the function.
    #[test]
    fn test_arith_float_mul_under_fast_mode_carries_the_fast_flag() {
        let f64_ty = HirType::F64;
        let expr = binop(
            &f64_ty,
            ArithOp::Mul,
            OverflowClaim::Wrapping,
            param(&f64_ty, 0),
            param(&f64_ty, 1),
        );
        let ir = probe_ir(
            &f64_ty,
            &[f64_ty.clone(), f64_ty.clone()],
            expr,
            FpMode::Fast,
        );
        assert_eq!(
            count_op_on(&ir, "fmul fast", "double"),
            1,
            "fast mode must stamp the multiply; IR was:\n{ir}"
        );
    }

    /// Strict mode is the control for the fast-mode test: the same multiply with no
    /// relaxation flag at all.
    #[test]
    fn test_arith_float_mul_under_strict_mode_carries_no_fast_flag() {
        let f64_ty = HirType::F64;
        let expr = binop(
            &f64_ty,
            ArithOp::Mul,
            OverflowClaim::Wrapping,
            param(&f64_ty, 0),
            param(&f64_ty, 1),
        );
        let ir = probe_ir(
            &f64_ty,
            &[f64_ty.clone(), f64_ty.clone()],
            expr,
            FpMode::Strict,
        );
        assert_eq!(count_op_on(&ir, "fmul", "double"), 1, "IR was:\n{ir}");
        assert!(
            !ir.contains("fast"),
            "strict mode must not relax the multiply:\n{ir}"
        );
    }

    /// A flagged add carries `nsw` that its twin lacks, so the cache must not hand one
    /// to the other: both occurrences keep their own flagged instruction.
    #[test]
    fn test_arith_repeated_flagged_add_is_not_reused_across_occurrences() {
        let i32_ty = HirType::I32;
        let flagged = || {
            binop(
                &i32_ty,
                ArithOp::Add,
                OverflowClaim::Proven,
                param(&i32_ty, 0),
                param(&i32_ty, 1),
            )
        };
        let sum = binop(
            &i32_ty,
            ArithOp::Add,
            OverflowClaim::Wrapping,
            flagged(),
            flagged(),
        );
        let ir = probe_ir(
            &i32_ty,
            &[i32_ty.clone(), i32_ty.clone()],
            sum,
            FpMode::Strict,
        );
        assert_eq!(
            count_op_on(&ir, "add nsw", "i32"),
            2,
            "each flagged add must keep its own `nsw` instruction; IR was:\n{ir}"
        );
    }

    /// A signed division keeps its guard per occurrence, so each `a / b` is a fresh
    /// `sdiv` rather than a reuse.
    #[test]
    fn test_arith_repeated_division_is_not_reused_across_occurrences() {
        let i32_ty = HirType::I32;
        let quotient = || {
            binop(
                &i32_ty,
                ArithOp::Div,
                OverflowClaim::Wrapping,
                param(&i32_ty, 0),
                param(&i32_ty, 1),
            )
        };
        let sum = binop(
            &i32_ty,
            ArithOp::Add,
            OverflowClaim::Wrapping,
            quotient(),
            quotient(),
        );
        let ir = probe_ir(
            &i32_ty,
            &[i32_ty.clone(), i32_ty.clone()],
            sum,
            FpMode::Strict,
        );
        assert_eq!(
            count_op_on(&ir, "sdiv", "i32"),
            2,
            "each division must lower to its own `sdiv`; IR was:\n{ir}"
        );
    }

    /// The cache key carries the operator: `(a + b) - (a - b)` must not answer the
    /// subtraction with the addition over the same operands.
    #[test]
    fn test_arith_same_operands_under_different_operators_are_not_conflated() {
        let i32_ty = HirType::I32;
        let sum = binop(
            &i32_ty,
            ArithOp::Add,
            OverflowClaim::Wrapping,
            param(&i32_ty, 0),
            param(&i32_ty, 1),
        );
        let difference = binop(
            &i32_ty,
            ArithOp::Sub,
            OverflowClaim::Wrapping,
            param(&i32_ty, 0),
            param(&i32_ty, 1),
        );
        let expr = binop(
            &i32_ty,
            ArithOp::Sub,
            OverflowClaim::Wrapping,
            sum,
            difference,
        );
        let ir = probe_ir(
            &i32_ty,
            &[i32_ty.clone(), i32_ty.clone()],
            expr,
            FpMode::Strict,
        );
        assert_eq!(
            count_op_on(&ir, "sub", "i32"),
            2,
            "the subtraction must survive the cache; IR was:\n{ir}"
        );
        assert_eq!(count_op_on(&ir, "add", "i32"), 1, "IR was:\n{ir}");
    }

    /// `(a * b) + (a * c)`: the cache key holds both operands, so a product over a
    /// different right operand is a second `mul`.
    #[test]
    fn test_arith_same_operator_over_different_operands_is_not_reused() {
        let i32_ty = HirType::I32;
        let left = binop(
            &i32_ty,
            ArithOp::Mul,
            OverflowClaim::Wrapping,
            param(&i32_ty, 0),
            param(&i32_ty, 1),
        );
        let right = binop(
            &i32_ty,
            ArithOp::Mul,
            OverflowClaim::Wrapping,
            param(&i32_ty, 0),
            param(&i32_ty, 2),
        );
        let expr = binop(&i32_ty, ArithOp::Add, OverflowClaim::Wrapping, left, right);
        let ir = probe_ir(
            &i32_ty,
            &[i32_ty.clone(), i32_ty.clone(), i32_ty.clone()],
            expr,
            FpMode::Strict,
        );
        assert_eq!(count_op_on(&ir, "mul", "i32"), 2, "IR was:\n{ir}");
    }

    #[test]
    fn test_arith_vector_int_add_is_lane_wise_with_no_guard() {
        let vec_ty = HirType::Vec {
            elem: Box::new(HirType::I32),
            lanes: LANES,
        };
        let expr = binop(
            &vec_ty,
            ArithOp::Add,
            OverflowClaim::Wrapping,
            param(&vec_ty, 0),
            param(&vec_ty, 1),
        );
        let ir = probe_ir(
            &vec_ty,
            &[vec_ty.clone(), vec_ty.clone()],
            expr,
            FpMode::Strict,
        );
        let lanes_ty = format!("<{LANES} x i32>");
        assert_eq!(count_op_on(&ir, "add", &lanes_ty), 1, "IR was:\n{ir}");
        assert!(!ir.contains("guard"), "addition has no divisor:\n{ir}");
    }

    /// Float lanes follow IEEE-754 like the scalar path, so a vector division by zero
    /// is `Inf` or `NaN` and not a trap.
    #[test]
    fn test_arith_vector_float_div_emits_no_zero_lane_guard() {
        let vec_ty = HirType::Vec {
            elem: Box::new(HirType::F32),
            lanes: LANES,
        };
        let expr = binop(
            &vec_ty,
            ArithOp::Div,
            OverflowClaim::Wrapping,
            param(&vec_ty, 0),
            param(&vec_ty, 1),
        );
        let ir = probe_ir(
            &vec_ty,
            &[vec_ty.clone(), vec_ty.clone()],
            expr,
            FpMode::Strict,
        );
        let lanes_ty = format!("<{LANES} x float>");
        assert_eq!(count_op_on(&ir, "fdiv", &lanes_ty), 1, "IR was:\n{ir}");
        assert!(!ir.contains("guard"), "a float lane needs no guard:\n{ir}");
    }

    /// A signed integer vector division guards its zero lane before the `sdiv`.
    #[test]
    fn test_arith_vector_signed_div_guards_the_zero_lane_before_sdiv() {
        let vec_ty = HirType::Vec {
            elem: Box::new(HirType::I32),
            lanes: LANES,
        };
        let expr = binop(
            &vec_ty,
            ArithOp::Div,
            OverflowClaim::Wrapping,
            param(&vec_ty, 0),
            param(&vec_ty, 1),
        );
        let ir = probe_ir(
            &vec_ty,
            &[vec_ty.clone(), vec_ty.clone()],
            expr,
            FpMode::Strict,
        );
        let lanes_ty = format!("<{LANES} x i32>");
        assert_eq!(count_op_on(&ir, "sdiv", &lanes_ty), 1, "IR was:\n{ir}");
        assert!(
            ir.contains("vdiv.guard.rzero"),
            "a signed vector division must guard the zero lane:\n{ir}"
        );
    }

    /// A vector `/` whose node sema stamped `guard`, over `i32` lanes.
    fn vector_division_stamped(guard: DivGuard) -> String {
        let vec_ty = HirType::Vec {
            elem: Box::new(HirType::I32),
            lanes: LANES,
        };
        let mut expr = binop(
            &vec_ty,
            ArithOp::Div,
            OverflowClaim::Wrapping,
            param(&vec_ty, 0),
            param(&vec_ty, 1),
        );
        if let HirExprKind::ArithBinary(b) = &mut expr.kind {
            b.div_mut().set_guard(Stamped::conservative(guard));
        }
        probe_ir(
            &vec_ty,
            &[vec_ty.clone(), vec_ty.clone()],
            expr,
            FpMode::Strict,
        )
    }

    /// Sema proved every lane's divisor `>= 1`, so neither the zero lane nor the
    /// `INT_MIN / -1` pair can occur and no guard block is emitted.
    #[test]
    fn test_arith_vector_division_with_a_proven_positive_divisor_emits_no_guard() {
        let ir = vector_division_stamped(DivGuard::ProvenPositiveDivisor);
        let lanes_ty = format!("<{LANES} x i32>");
        assert_eq!(count_op_on(&ir, "sdiv", &lanes_ty), 1, "IR was:\n{ir}");
        assert!(
            !ir.contains("guard"),
            "a proven-positive vector divisor needs no guard:\n{ir}"
        );
    }

    /// Loop-invariance proves nothing about a lane's sign, so the guard stays.
    #[test]
    fn test_arith_vector_division_with_an_invariant_divisor_keeps_the_guard() {
        let ir = vector_division_stamped(DivGuard::MagicMultiplyInvariant);
        assert!(
            ir.contains("vdiv.guard.rzero"),
            "an unproven vector divisor keeps its zero-lane guard:\n{ir}"
        );
    }

    #[test]
    fn test_arith_vector_float_mod_is_frem_over_each_lane() {
        let vec_ty = HirType::Vec {
            elem: Box::new(HirType::F64),
            lanes: PAIR_LANES,
        };
        let expr = binop(
            &vec_ty,
            ArithOp::Mod,
            OverflowClaim::Wrapping,
            param(&vec_ty, 0),
            param(&vec_ty, 1),
        );
        let ir = probe_ir(
            &vec_ty,
            &[vec_ty.clone(), vec_ty.clone()],
            expr,
            FpMode::Strict,
        );
        let lanes_ty = format!("<{PAIR_LANES} x double>");
        assert_eq!(count_op_on(&ir, "frem", &lanes_ty), 1, "IR was:\n{ir}");
    }

    /// `a + b` over two `i32` parameters under `meaning`, as IR text.
    fn i32_sum_ir(meaning: OverflowClaim) -> String {
        let i32_ty = HirType::I32;
        let sum = binop(
            &i32_ty,
            ArithOp::Add,
            meaning,
            param(&i32_ty, 0),
            param(&i32_ty, 1),
        );
        probe_ir(
            &i32_ty,
            &[i32_ty.clone(), i32_ty.clone()],
            sum,
            FpMode::Strict,
        )
    }

    /// An exact sum the engine proved in range is a flagged `add` and carries no
    /// check at all.
    #[test]
    fn test_arith_proven_exact_add_is_flagged_and_unchecked() {
        let ir = i32_sum_ir(OverflowClaim::Proven);
        assert_eq!(count_op_on(&ir, "add nsw", "i32"), 1, "IR was:\n{ir}");
        assert!(
            !ir.contains("with.overflow"),
            "a proven sum needs no check:\n{ir}"
        );
        assert!(
            !ir.contains("arith.ovf"),
            "a proven sum needs no guard:\n{ir}"
        );
    }

    /// A plain sum nothing proved lowers as the policy says: the overflow
    /// intrinsic and the abort on its bit when the plain operator traps, the
    /// plain `add` when it wraps.
    #[test]
    fn test_arith_unproven_plain_add_follows_the_plain_operator_policy() {
        let ir = i32_sum_ir(OverflowClaim::Unproven);
        assert_unproven_plain(&ir, "llvm.sadd.with.overflow.i32", "add i32");
        let guard = ir.contains("arith.ovf.panic");
        let traps = ArithOverflow::PLAIN_OPERATOR == PlainOverflow::Traps;
        assert_eq!(
            guard, traps,
            "the guard block exists iff the sum traps:\n{ir}"
        );
    }

    /// A wrapping sum is the plain instruction, with neither flag nor check.
    #[test]
    fn test_arith_wrapping_add_is_the_plain_instruction() {
        let ir = i32_sum_ir(OverflowClaim::Wrapping);
        assert_eq!(count_op_on(&ir, "add", "i32"), 1, "IR was:\n{ir}");
        assert!(
            !ir.contains("nsw") && !ir.contains("with.overflow"),
            "IR was:\n{ir}"
        );
    }

    /// A saturating sum clamps through LLVM's own intrinsic.
    #[test]
    fn test_arith_saturating_add_uses_the_saturating_intrinsic() {
        let ir = i32_sum_ir(OverflowClaim::Saturating);
        assert!(ir.contains("llvm.sadd.sat.i32"), "IR was:\n{ir}");
        assert!(!ir.contains("arith.ovf"), "a clamp has no guard:\n{ir}");
    }
}
