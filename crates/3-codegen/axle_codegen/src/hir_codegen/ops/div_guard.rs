//! Divisor UB guards for integer and float `/` `%`, and the reading of sema's
//! per-node [`DivFacts`] into the plan the emission sites follow.
//!
//! # Pipeline role
//!
//! Entry: an `HirArithBinary` whose `div` facts an `axle_sema` divisor analysis
//! stamped. Exit: the guard basic blocks around the operation, if the plan calls
//! for them. Nothing here inspects operand shape to decide whether a guard is
//! needed — [`plan`] reads the stamped fact and the emitters obey it (CONV-001).
//! The one thing read off the LLVM values is compile-time constness, which is an
//! LLVM property sema cannot see.

use axle_hir::{
    ArithOp, DivGuard, HirArithBinary, HirType, Interval, ProvenRange, ScalarSignedness,
};

use axle_codegen_kernel::compare::{FloatCmp, IntCmp};
use axle_codegen_kernel::ir::{Float, Int};
use axle_codegen_kernel::widths::SignFill;

use super::guard_msg;
use crate::error::CodegenError;
use crate::hir_codegen::ops::const_div;
use crate::hir_codegen::runtime_call::emit_runtime_guard;
use crate::hir_codegen::ProgramCodegen;
use crate::labels;

/// Whether codegen must emit the div/mod guard for a node, or sema proved it
/// dead.
///
/// `Elide` is set only when the node's stamped [`axle_hir::DivGuard`] answers
/// `needs_zero_guard() == false`. For an integer division the divisor is proven
/// `>= 1`, which rules out both the `divisor == 0` and the `INT_MIN / -1` shapes
/// at once, so the guard is dead on the signed and the unsigned path alike. For a
/// float division the divisor is proven not `±0.0`, the only shape that guard
/// traps.
#[derive(Debug, Clone, Copy)]
pub(in crate::hir_codegen) enum SignedDivGuard {
    /// Emit the runtime guard (the conservative default).
    Emit,
    /// Skip the guard — sema proved the divisor `>= 1` (integer) or not `±0.0`
    /// (float).
    Elide,
}

/// How one integer `Div` / `Mod` is emitted: with or without the divisor guard,
/// and as the signed or the unsigned instruction.
#[derive(Debug, Clone, Copy)]
pub(in crate::hir_codegen) struct DivPlan {
    /// Whether the runtime guard is still live.
    pub guard: SignedDivGuard,
    /// Which instruction family the operation lowers to.
    pub signedness: ScalarSignedness,
}

/// Read the node's stamped [`axle_hir::DivFacts`] into the emission plan.
///
/// Two independent stamps answer two questions. The guard plan says what must
/// still be emitted around the operation; the operand ranges say whether the
/// signed and unsigned results coincide, which is what picks `udiv`/`urem`.
/// Both come off the node, so an inlined or monomorphised copy carries its own
/// plan instead of inheriting a neighbour's.
///
/// The unsigned form drops the `INT_MIN / -1` clause for free — that overflow
/// has no unsigned counterpart — but keeps the zero clause: `>= 0` does not
/// imply `!= 0`, and `udiv x, 0` is as much poison as `sdiv x, 0`.
pub(in crate::hir_codegen) fn plan(b: &HirArithBinary) -> DivPlan {
    let facts = b.div_facts();
    let guard = guard_of(*facts.guard);
    let signedness = if matches!(b.op, ArithOp::Div | ArithOp::Mod)
        && proven_nonneg(*facts.lhs_range)
        && proven_nonneg(*facts.rhs_range)
    {
        ScalarSignedness::Unsigned
    } else {
        b.signedness
    };
    DivPlan { guard, signedness }
}

/// Read the node's stamped plan into the float division's guard decision.
///
/// A float division has no overflow shape and no signedness to pick, so the
/// zero-divisor half of the plan is the whole question. An unstamped node
/// answers `Emit`: a missed proof costs one compare and branch, never a silent
/// divide-by-zero.
pub(in crate::hir_codegen) fn float_guard(b: &HirArithBinary) -> SignedDivGuard {
    guard_of(*b.div_facts().guard)
}

/// The zero-divisor guard decision a stamped plan answers.
fn guard_of(plan: DivGuard) -> SignedDivGuard {
    if plan.needs_zero_guard() {
        SignedDivGuard::Emit
    } else {
        SignedDivGuard::Elide
    }
}

/// Whether the interval analysis proved the value `>= 0`.
///
/// An inert bound counts: inertness says the proof is not worth announcing to
/// the optimiser as an assumption, not that it fails to hold, and the
/// instruction selection here consumes the fact rather than announcing it.
pub(in crate::hir_codegen) fn proven_nonneg(range: ProvenRange) -> bool {
    range.interval().is_some_and(Interval::is_nonneg)
}

/// Emit the divisor UB guard for an integer `/` `%` that sema did not prove
/// guard-free, in the shape the operand signedness makes UB: the signed path
/// adds the `INT_MIN / -1` overflow clause to the zero clause, the unsigned
/// path carries the zero clause alone. Either is skipped when the
/// constant-folded operands already rule the shape out — the only witness of
/// non-zero-ness codegen may read besides sema's stamp, since a divisor proven
/// merely `>= 0` can still be `0` at run time.
pub(in crate::hir_codegen) fn emit_div_guard<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    l: Int<'ctx>,
    r: Int<'ctx>,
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

/// Emit `if (r == 0) { abort; }` before an unsigned div / rem so LLVM never
/// sees the `udiv x, 0` poison shape. The signed path's `INT_MIN / -1` clause
/// is absent: that overflow does not exist for `udiv`/`urem`, which is the whole
/// win of the unsigned selection — only the necessary compare stays.
fn emit_unsigned_div_guard<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    r: Int<'ctx>,
) -> Result<(), CodegenError> {
    let zero = r.repr().const_zero();
    let bad = cg
        .ir()
        .int_compare(IntCmp::Eq, r, zero, labels::LL_UDIV_GUARD_RZERO)?;
    emit_runtime_guard(
        cg,
        bad,
        labels::LL_UDIV_GUARD_PANIC,
        labels::LL_UDIV_GUARD_OK,
        labels::LL_UDIV_GUARD_ABORT,
        guard_msg::UNSIGNED_DIV,
    )
}

/// Emit `if (r == 0 || (r == -1 && l == INT_MIN)) { abort; }` before a
/// signed-div / -rem so LLVM never sees the poison shape. `axle_panic_msg`
/// carries a specific diagnostic to stderr — the user sees the actual cause
/// instead of the generic "unhandled exception at 0x0".
fn emit_signed_div_guard<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    l: Int<'ctx>,
    r: Int<'ctx>,
) -> Result<(), CodegenError> {
    let int_ty = l.repr();
    let zero = int_ty.const_zero();
    let neg_one = int_ty.const_all_ones();
    let width = int_ty.bits();
    // INT_MIN as a width-correct constant (sign bit set, rest clear).
    // `const_bits(int_ty, 0x8000…, SignFill::Zeroed)` works for every supported width and
    // matches LLVM's IntegerType layout. The bit pattern is the shared
    // `HirType::int_min_u64` so the scalar and vector guards agree.
    let int_min = cg
        .ir()
        .const_bits(int_ty, HirType::int_min_u64(width), SignFill::Zeroed);

    let r_is_zero = cg
        .ir()
        .int_compare(IntCmp::Eq, r, zero, labels::LL_SDIV_GUARD_RZERO)?;
    let r_is_neg_one = cg
        .ir()
        .int_compare(IntCmp::Eq, r, neg_one, labels::LL_SDIV_GUARD_RNEG1)?;
    let l_is_min = cg
        .ir()
        .int_compare(IntCmp::Eq, l, int_min, labels::LL_SDIV_GUARD_LMIN)?;
    let overflow = cg
        .ir()
        .cond_and(r_is_neg_one, l_is_min, labels::LL_SDIV_GUARD_OVF)?;
    let bad = cg
        .ir()
        .cond_or(r_is_zero, overflow, labels::LL_SDIV_GUARD_BAD)?;

    // Shared `emit_runtime_guard` owns panic_bb / ok_bb / cond_branch /
    // position_at_end. This site only builds the diagnostic condition.
    emit_runtime_guard(
        cg,
        bad,
        labels::LL_SDIV_GUARD_PANIC,
        labels::LL_SDIV_GUARD_OK,
        labels::LL_SDIV_GUARD_ABORT,
        guard_msg::SIGNED_DIV,
    )
}

/// `true` when `r` is a compile-time float constant that is not `±0.0`, so the
/// divisor-zero guard is provably dead and can be skipped (the same conclusion
/// sema reaches for a literal divisor). A non-constant or constant-zero divisor
/// returns `false` and keeps the guard.
///
/// A constant `NaN` returns `true` (it is `!= 0.0`) and so skips the guard —
/// intentional: `x / NaN` is `NaN`, not a divide-by-zero divergence to `±Inf`,
/// so there is nothing to trap. The guard targets the zero divisor specifically.
pub(in crate::hir_codegen) fn is_const_nonzero_float(r: Float<'_>) -> bool {
    matches!(r.constant(), Some(v) if v != 0.0)
}

/// Emit `if (r == 0.0) { abort; }` before a float div / rem. The ordered-equal
/// compare (`OEQ`) catches `+0.0` and `-0.0` (both make the division diverge to
/// `±Inf`) while letting a `NaN` divisor through — `x / NaN` is `NaN`, not a
/// zero-divide. `axle_panic_msg` names the cause on stderr.
pub(in crate::hir_codegen) fn emit_float_div_guard<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    r: Float<'ctx>,
) -> Result<(), CodegenError> {
    let zero = r.repr().const_zero();
    let bad = cg
        .ir()
        .float_compare(FloatCmp::Eq, r, zero, labels::LL_FDIV_GUARD_RZERO)?;
    emit_runtime_guard(
        cg,
        bad,
        labels::LL_FDIV_GUARD_PANIC,
        labels::LL_FDIV_GUARD_OK,
        labels::LL_FDIV_GUARD_ABORT,
        guard_msg::FLOAT_DIV,
    )
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir::{DivFacts, DivGuard, HirExpr, HirExprKind, HirNodeId, HirType, Stamped};

    use super::*;

    fn lit(v: i128) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I64,
            HirExprKind::IntLiteral(v),
        )
    }

    fn div_node(div: Option<DivFacts>) -> HirArithBinary {
        HirArithBinary {
            op: ArithOp::Div,
            lhs: Box::new(lit(7)),
            rhs: Box::new(lit(3)),
            unified_ty: HirType::I64,
            signedness: ScalarSignedness::Signed,
            div: div.map(Box::new),
            exactness: Default::default(),
        }
    }

    #[test]
    fn test_plan_unstamped_division_keeps_the_guard_and_stays_signed() {
        // The conservative direction: a node no analysis reached costs a
        // compare and a slow instruction, never a dropped guard.
        let p = plan(&div_node(None));
        assert!(matches!(p.guard, SignedDivGuard::Emit));
        assert_eq!(p.signedness, ScalarSignedness::Signed);
    }

    #[test]
    fn test_plan_proven_positive_divisor_elides_the_guard() {
        let p = plan(&div_node(Some(DivFacts {
            guard: Stamped::conservative(DivGuard::ProvenPositiveDivisor),
            ..Default::default()
        })));
        assert!(matches!(p.guard, SignedDivGuard::Elide));
    }

    #[test]
    fn test_plan_loop_invariance_alone_keeps_the_guard() {
        // Invariance proves the divisor does not change, not that it is
        // non-zero — dropping the guard here would be the UB the split
        // between the two questions exists to prevent.
        let p = plan(&div_node(Some(DivFacts {
            guard: Stamped::conservative(DivGuard::MagicMultiplyInvariant),
            ..Default::default()
        })));
        assert!(matches!(p.guard, SignedDivGuard::Emit));
    }

    #[test]
    fn test_float_guard_unstamped_division_keeps_the_guard() {
        assert!(matches!(float_guard(&div_node(None)), SignedDivGuard::Emit));
    }

    #[test]
    fn test_float_guard_proven_nonzero_divisor_elides_the_guard() {
        let node = div_node(Some(DivFacts {
            guard: Stamped::conservative(DivGuard::ProvenPositiveDivisor),
            ..Default::default()
        }));
        assert!(matches!(float_guard(&node), SignedDivGuard::Elide));
    }

    #[test]
    fn test_float_guard_loop_invariance_alone_keeps_the_guard() {
        let node = div_node(Some(DivFacts {
            guard: Stamped::conservative(DivGuard::MagicMultiplyInvariant),
            ..Default::default()
        }));
        assert!(matches!(float_guard(&node), SignedDivGuard::Emit));
    }

    #[test]
    fn test_plan_both_operands_proven_nonneg_selects_the_unsigned_form() {
        let nonneg = Stamped::conservative(ProvenRange::Proven(Interval::range(0, 100)));
        let p = plan(&div_node(Some(DivFacts {
            lhs_range: nonneg,
            rhs_range: nonneg,
            ..Default::default()
        })));
        assert_eq!(p.signedness, ScalarSignedness::Unsigned);
        // `>= 0` does not imply `!= 0`: the zero guard survives the switch.
        assert!(matches!(p.guard, SignedDivGuard::Emit));
    }

    #[test]
    fn test_plan_one_unproven_operand_stays_signed() {
        let nonneg = Stamped::conservative(ProvenRange::Proven(Interval::range(0, 100)));
        let p = plan(&div_node(Some(DivFacts {
            lhs_range: nonneg,
            ..Default::default()
        })));
        assert_eq!(p.signedness, ScalarSignedness::Signed);
    }

    #[test]
    fn test_plan_negative_lower_bound_does_not_select_the_unsigned_form() {
        // The failure this closes: a general proven range is not a positivity
        // proof, and reading one as such would lower `-1 / 2` to `udiv`.
        let spans_zero = Stamped::conservative(ProvenRange::Proven(Interval::range(-4, 4)));
        let p = plan(&div_node(Some(DivFacts {
            lhs_range: spans_zero,
            rhs_range: spans_zero,
            ..Default::default()
        })));
        assert_eq!(p.signedness, ScalarSignedness::Signed);
    }

    #[test]
    fn test_proven_nonneg_counts_an_inert_bound_and_rejects_an_unknown_one() {
        assert!(proven_nonneg(ProvenRange::ProvenButInert(Interval::range(
            0, 8
        ))));
        assert!(!proven_nonneg(ProvenRange::Unknown));
    }
}
