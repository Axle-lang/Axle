//! Divisor UB guards for integer and float `/` `%`, and the reading of sema's
//! per-node [`axle_hir::DivFacts`] into the plan the emission sites follow.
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
use axle_codegen_kernel::ir::{Cond, Float, Int};
use axle_codegen_kernel::widths::SignFill;

use super::const_div;
use super::guard_msg;
use crate::error::CodegenError;
use crate::hir_codegen::runtime_call::{emit_runtime_guard, GuardLabels};
use crate::hir_codegen::ProgramCodegen;
use crate::labels;

/// Which clauses of a division's runtime guard codegen still emits.
///
/// Two shapes trap: a zero divisor, and — signed only — `INT_MIN / -1`, whose
/// quotient is not representable. A float division has the first alone.
#[derive(Debug, Clone, Copy)]
pub(in crate::hir_codegen) enum DivGuardClauses {
    /// Every clause the operation's signedness makes UB (the conservative
    /// default).
    Full,
    /// The zero-divisor clause alone: one signed operand proven `>= 0` rules
    /// out `INT_MIN / -1`, since the dividend is not `INT_MIN` and the divisor
    /// is not `-1`.
    ZeroDivisorOnly,
    /// No guard: sema proved the divisor `>= 1` (integer), which excludes both
    /// shapes, or not `±0.0` (float).
    Elided,
}

impl DivGuardClauses {
    /// `true` when some clause is still emitted.
    pub(in crate::hir_codegen) fn is_emitted(self) -> bool {
        !matches!(self, Self::Elided)
    }

    /// These clauses once `INT_MIN / -1` is known impossible.
    fn without_overflow(self) -> Self {
        match self {
            Self::Full | Self::ZeroDivisorOnly => Self::ZeroDivisorOnly,
            Self::Elided => Self::Elided,
        }
    }
}

/// How one integer `Div` / `Mod` is emitted: which guard clauses remain, and
/// whether it lowers to the signed or the unsigned instruction.
#[derive(Debug, Clone, Copy)]
pub(in crate::hir_codegen) struct DivPlan {
    /// The guard clauses still live.
    pub clauses: DivGuardClauses,
    /// Which instruction family the operation lowers to.
    pub signedness: ScalarSignedness,
}

/// Read the node's stamped [`axle_hir::DivFacts`] into the emission plan.
///
/// Two independent stamps answer two questions. The guard says what must still
/// be emitted around the operation; the operand ranges say whether the signed
/// and unsigned results coincide. Both come off the node, so an inlined or
/// monomorphised copy carries its own plan instead of inheriting a neighbour's.
///
/// * Both operands `>= 0`: the unsigned form (`udiv`/`urem`), which has no
///   `INT_MIN / -1` shape. It keeps the zero clause — `>= 0` does not imply
///   `!= 0`, and `udiv x, 0` is as much poison as `sdiv x, 0`.
/// * One operand `>= 0`: stays signed, but `INT_MIN / -1` needs a dividend
///   that can be `INT_MIN` and a divisor that can be `-1`, so the overflow
///   clause goes.
pub(in crate::hir_codegen) fn plan(b: &HirArithBinary) -> DivPlan {
    let facts = b.div_facts();
    let clauses = clauses_of(*facts.guard);
    if !matches!(b.op, ArithOp::Div | ArithOp::Mod) {
        return DivPlan {
            clauses,
            signedness: b.signedness,
        };
    }
    let dividend_nonneg = proven_nonneg(*facts.lhs_range);
    let divisor_nonneg = proven_nonneg(*facts.rhs_range);
    let signedness = if dividend_nonneg && divisor_nonneg {
        ScalarSignedness::Unsigned
    } else {
        b.signedness
    };
    let clauses = if signedness.is_signed() && (dividend_nonneg || divisor_nonneg) {
        clauses.without_overflow()
    } else {
        clauses
    };
    DivPlan {
        clauses,
        signedness,
    }
}

/// Read the node's stamped guard into the float division's decision.
///
/// A float division has no overflow shape and no signedness to pick, so the
/// zero-divisor half of the plan is the whole question. An unstamped node
/// answers `Full`: a missed proof costs one compare and branch, never a silent
/// divide-by-zero.
pub(in crate::hir_codegen) fn float_clauses(b: &HirArithBinary) -> DivGuardClauses {
    clauses_of(*b.div_facts().guard)
}

/// The clauses a stamped guard leaves to emit.
fn clauses_of(guard: DivGuard) -> DivGuardClauses {
    if guard.needs_zero_guard() {
        DivGuardClauses::Full
    } else {
        DivGuardClauses::Elided
    }
}

/// Whether the interval analysis proved the value `>= 0`.
///
/// An inert bound counts: inertness says the proof is not worth announcing to
/// the optimiser as an assumption, not that it fails to hold, and the
/// instruction selection here consumes the fact rather than announcing it.
fn proven_nonneg(range: ProvenRange) -> bool {
    range.interval().is_some_and(Interval::is_nonneg)
}

/// Emit the divisor guard for an integer `/` `%` in the shape `clauses` and the
/// operand signedness call for: the unsigned path carries the zero clause
/// alone, the signed path adds the `INT_MIN / -1` clause unless `clauses` rules
/// it out. Skipped when the constant-folded operands already rule the shape out
/// — the only witness of non-zero-ness codegen may read besides sema's stamp,
/// since a divisor proven merely `>= 0` can still be `0` at run time.
pub(in crate::hir_codegen) fn emit_div_guard<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    l: Int<'ctx>,
    r: Int<'ctx>,
    signedness: ScalarSignedness,
    clauses: DivGuardClauses,
) -> Result<(), CodegenError> {
    if !clauses.is_emitted() {
        return Ok(());
    }
    if signedness.is_signed() {
        if const_div::is_const_signed_div_safe(l, r) {
            return Ok(());
        }
        emit_signed_div_guard(cg, l, r, clauses)
    } else if const_div::is_const_unsigned_div_safe(r) {
        Ok(())
    } else {
        emit_unsigned_div_guard(cg, r)
    }
}

/// The three basic blocks a guard branches between, named per operand family so
/// the same failure reads the same in the IR whichever path emitted it.
#[derive(Clone, Copy)]
struct GuardBlocks {
    panic: &'static str,
    ok: &'static str,
    abort: &'static str,
}

impl GuardBlocks {
    const UNSIGNED: Self = Self {
        panic: labels::LL_UDIV_GUARD_PANIC,
        ok: labels::LL_UDIV_GUARD_OK,
        abort: labels::LL_UDIV_GUARD_ABORT,
    };
    const SIGNED: Self = Self {
        panic: labels::LL_SDIV_GUARD_PANIC,
        ok: labels::LL_SDIV_GUARD_OK,
        abort: labels::LL_SDIV_GUARD_ABORT,
    };
    const FLOAT: Self = Self {
        panic: labels::LL_FDIV_GUARD_PANIC,
        ok: labels::LL_FDIV_GUARD_OK,
        abort: labels::LL_FDIV_GUARD_ABORT,
    };

    /// Branch to the panic block when `traps` holds. `axle_panic_msg` carries
    /// `message` to stderr, so the user sees the actual cause instead of the
    /// generic "unhandled exception at 0x0".
    fn emit<'ctx, 'hir>(
        self,
        cg: &mut ProgramCodegen<'ctx, 'hir>,
        traps: Cond<'ctx>,
        message: &str,
    ) -> Result<(), CodegenError> {
        let labels = GuardLabels {
            panic: self.panic,
            ok: self.ok,
            abort: self.abort,
        };
        emit_runtime_guard(cg, traps, labels, message)
    }
}

/// `r == 0`, named by `label` for the family that asks.
fn divisor_is_zero<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    r: Int<'ctx>,
    label: &str,
) -> Result<Cond<'ctx>, CodegenError> {
    let zero = r.repr().const_zero();
    Ok(cg.ir().int_compare(IntCmp::Eq, r, zero, label)?)
}

/// `if (r == 0) { abort; }` before an unsigned div / rem, so LLVM never sees
/// the `udiv x, 0` poison shape.
fn emit_unsigned_div_guard<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    r: Int<'ctx>,
) -> Result<(), CodegenError> {
    let traps = divisor_is_zero(cg, r, labels::LL_UDIV_GUARD_RZERO)?;
    GuardBlocks::UNSIGNED.emit(cg, traps, guard_msg::UNSIGNED_DIV)
}

/// `if (r == 0 || (r == -1 && l == INT_MIN)) { abort; }` before a signed
/// div / rem, so LLVM never sees the poison shape; under
/// [`DivGuardClauses::ZeroDivisorOnly`], `if (r == 0) { abort; }`.
fn emit_signed_div_guard<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    l: Int<'ctx>,
    r: Int<'ctx>,
    clauses: DivGuardClauses,
) -> Result<(), CodegenError> {
    let by_zero = divisor_is_zero(cg, r, labels::LL_SDIV_GUARD_RZERO)?;
    match clauses {
        DivGuardClauses::Elided => Ok(()),
        DivGuardClauses::ZeroDivisorOnly => {
            GuardBlocks::SIGNED.emit(cg, by_zero, guard_msg::SIGNED_DIV_ZERO)
        }
        DivGuardClauses::Full => {
            let overflows = signed_division_overflows(cg, l, r)?;
            let traps = cg
                .ir()
                .cond_or(by_zero, overflows, labels::LL_SDIV_GUARD_BAD)?;
            GuardBlocks::SIGNED.emit(cg, traps, guard_msg::SIGNED_DIV)
        }
    }
}

/// `r == -1 && l == INT_MIN`: the one signed quotient LLVM cannot represent.
fn signed_division_overflows<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    l: Int<'ctx>,
    r: Int<'ctx>,
) -> Result<Cond<'ctx>, CodegenError> {
    let int_ty = l.repr();
    let neg_one = int_ty.const_all_ones();
    // Width-correct INT_MIN from the shared `HirType::int_min_u64`, so the
    // scalar and vector guards agree.
    let int_min = cg.ir().const_bits(
        int_ty,
        HirType::int_min_u64(int_ty.bits()),
        SignFill::Zeroed,
    );
    let divisor_is_neg_one =
        cg.ir()
            .int_compare(IntCmp::Eq, r, neg_one, labels::LL_SDIV_GUARD_RNEG1)?;
    let dividend_is_min =
        cg.ir()
            .int_compare(IntCmp::Eq, l, int_min, labels::LL_SDIV_GUARD_LMIN)?;
    Ok(cg.ir().cond_and(
        divisor_is_neg_one,
        dividend_is_min,
        labels::LL_SDIV_GUARD_OVF,
    )?)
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

/// `if (r == 0.0) { abort; }` before a float div / rem. The ordered-equal
/// compare (`OEQ`) catches `+0.0` and `-0.0` (both make the division diverge to
/// `±Inf`) while letting a `NaN` divisor through — `x / NaN` is `NaN`, not a
/// zero-divide. `axle_panic_msg` names the cause on stderr.
pub(in crate::hir_codegen) fn emit_float_div_guard<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    r: Float<'ctx>,
) -> Result<(), CodegenError> {
    let zero = r.repr().const_zero();
    let traps = cg
        .ir()
        .float_compare(FloatCmp::Eq, r, zero, labels::LL_FDIV_GUARD_RZERO)?;
    GuardBlocks::FLOAT.emit(cg, traps, guard_msg::FLOAT_DIV)
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir::{DivFacts, HirExpr, HirExprKind, HirNodeId, Stamped};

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

    fn proven(lo: i128, hi: i128) -> Stamped<ProvenRange> {
        Stamped::conservative(ProvenRange::Proven(Interval::range(lo, hi)))
    }

    #[test]
    fn test_plan_unstamped_division_keeps_the_guard_and_stays_signed() {
        // The conservative direction: a node no analysis reached costs a
        // compare and a slow instruction, never a dropped guard.
        let p = plan(&div_node(None));
        assert!(matches!(p.clauses, DivGuardClauses::Full));
        assert_eq!(p.signedness, ScalarSignedness::Signed);
    }

    #[test]
    fn test_plan_proven_positive_divisor_elides_the_guard() {
        let p = plan(&div_node(Some(DivFacts {
            guard: Stamped::conservative(DivGuard::ProvenPositiveDivisor),
            ..Default::default()
        })));
        assert!(matches!(p.clauses, DivGuardClauses::Elided));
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
        assert!(matches!(p.clauses, DivGuardClauses::Full));
    }

    #[test]
    fn test_float_clauses_unstamped_division_keeps_the_guard() {
        assert!(matches!(
            float_clauses(&div_node(None)),
            DivGuardClauses::Full
        ));
    }

    #[test]
    fn test_float_clauses_proven_nonzero_divisor_elides_the_guard() {
        let node = div_node(Some(DivFacts {
            guard: Stamped::conservative(DivGuard::ProvenPositiveDivisor),
            ..Default::default()
        }));
        assert!(matches!(float_clauses(&node), DivGuardClauses::Elided));
    }

    #[test]
    fn test_float_clauses_loop_invariance_alone_keeps_the_guard() {
        let node = div_node(Some(DivFacts {
            guard: Stamped::conservative(DivGuard::MagicMultiplyInvariant),
            ..Default::default()
        }));
        assert!(matches!(float_clauses(&node), DivGuardClauses::Full));
    }

    #[test]
    fn test_plan_both_operands_proven_nonneg_selects_the_unsigned_form() {
        let p = plan(&div_node(Some(DivFacts {
            lhs_range: proven(0, 100),
            rhs_range: proven(0, 100),
            ..Default::default()
        })));
        assert_eq!(p.signedness, ScalarSignedness::Unsigned);
        // `>= 0` does not imply `!= 0`: the zero guard survives the switch.
        assert!(matches!(p.clauses, DivGuardClauses::Full));
    }

    #[test]
    fn test_plan_one_nonneg_operand_drops_the_overflow_clause_and_stays_signed() {
        let dividend = plan(&div_node(Some(DivFacts {
            lhs_range: proven(0, 100),
            ..Default::default()
        })));
        let divisor = plan(&div_node(Some(DivFacts {
            rhs_range: proven(0, 100),
            ..Default::default()
        })));
        for p in [dividend, divisor] {
            assert_eq!(p.signedness, ScalarSignedness::Signed);
            assert!(matches!(p.clauses, DivGuardClauses::ZeroDivisorOnly));
        }
    }

    #[test]
    fn test_plan_negative_lower_bound_does_not_select_the_unsigned_form() {
        // The failure this closes: a general proven range is not a positivity
        // proof, and reading one as such would lower `-1 / 2` to `udiv`.
        let p = plan(&div_node(Some(DivFacts {
            lhs_range: proven(-4, 4),
            rhs_range: proven(-4, 4),
            ..Default::default()
        })));
        assert_eq!(p.signedness, ScalarSignedness::Signed);
        assert!(matches!(p.clauses, DivGuardClauses::Full));
    }

    #[test]
    fn test_proven_nonneg_counts_an_inert_bound_and_rejects_an_unknown_one() {
        assert!(proven_nonneg(ProvenRange::ProvenButInert(Interval::range(
            0, 8
        ))));
        assert!(!proven_nonneg(ProvenRange::Unknown));
    }
}
