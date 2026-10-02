//! Write a converged interval onto the node that carries it.
//!
//! [`super::RangeCtx::mark_nonneg`] records a proof against a node id; these
//! functions state a proof on the node itself, at the three positions that hold
//! one — a `Div` / `Mod` operand, a call argument, and a narrowing cast. All are
//! called from [`super::eval`] on the converged stamping pass, beside the
//! recording call, so the two cannot say different things about one value.
//!
//! Entry: an operation or a call, and what this round proved about its
//! operands. Exit: the node carrying exactly that, and the conservative
//! "nothing proven" default wherever this round proved nothing — the recording
//! map is rebuilt each run, so a bound an earlier HIR shape justified must not
//! outlive it on the node either.
//!
//! Every verdict here is the single reader's
//! ([`crate::hir_analyses::nonneg_facts`]), so an interval it refuses — ⊥, the
//! contradiction a guard narrowing leaves behind — is recorded as *nothing
//! proven* rather than as a bound. That is what lets every downstream consumer
//! of [`axle_hir::HirProgram::nonneg_values`] read an entry as a proof without
//! re-deciding whether it is one.

use axle_hir::{
    HirArithBinary, HirCallExpr, HirCastExpr, NarrowingFit, PassId, ProvenRange, Reason, Stamped,
};

use axle_sema_kernel::interval::Interval;

use crate::hir_analyses::nonneg_facts::{
    interval_proves_nonneg, interval_proves_positive, SRC_RANGE,
};
use crate::hir_analyses::range::env::Env;
use crate::hir_analyses::range::eval::eval;
use crate::hir_analyses::range::RangeCtx;

/// State what this round proved about a division's two operands.
///
/// `proven` is `Some((dividend, divisor))` only when **both** are non-negative:
/// that is the condition under which codegen may pick the unsigned form, and a
/// one-sided proof is not it.
pub(super) fn div_operands(b: &mut HirArithBinary, proven: Option<(Interval, Interval)>) {
    let Some((l, r)) = proven else {
        // Nothing proven this round; only an allocated plan can hold a stale
        // claim, and allocating one to write the default into would defeat the
        // point of boxing it.
        if let Some(facts) = b.div.as_mut() {
            facts.lhs_range = Stamped::conservative(ProvenRange::Unknown);
            facts.rhs_range = Stamped::conservative(ProvenRange::Unknown);
        }
        return;
    };
    // The divisor's reason separates the bound that discharges both
    // signed-`idiv` faults from one that merely excludes a negative value:
    // `>= 1` kills the guard, `>= 0` does not.
    let why = if interval_proves_positive(r, SRC_RANGE) {
        Reason::ProvenPositiveDivisorRange
    } else {
        Reason::ProvenNonNegativeCount
    };
    let facts = b.div_mut();
    facts.lhs_range = Stamped::new(
        ProvenRange::Proven(l),
        PassId::Range,
        Reason::ProvenNonNegativeCount,
    );
    facts.rhs_range = Stamped::new(ProvenRange::Proven(r), PassId::Range, why);
}

/// Evaluate every argument of `c`, recording what each is proven to be — in the
/// context's map and, positionally, on the call itself.
///
/// An integer argument proven `>= 0` lets codegen emit `assume(arg >= lo)` at
/// the call site — plus `assume(arg <= hi)` when the upper bound is finite — so
/// an inlined accessor's `index < 0` guard, its upper bounds guard when the
/// recorded `hi` is tight enough, and the `T | null` they feed all fold away.
/// `self` / pointer arguments aren't integers and are skipped.
///
/// The returned list is every **integer** argument's interval, in order — what a
/// conditional return summary's premise is checked against
/// ([`axle_hir::HirReturnBound`]). A non-integer argument contributes nothing
/// rather than an unprovable ⊤: a `HashMap` receiver has no interval, and counting
/// one would refuse every call that takes an object. Collected on the fixpoint pass
/// as well as the stamping one, deliberately — a premise that held only while
/// stamping would give the two passes different intervals for the same node.
pub(super) fn call_args(
    ctx: &RangeCtx,
    env: &mut Env,
    c: &mut HirCallExpr,
    stamp: bool,
) -> Vec<Interval> {
    // A slot is minted for **every** argument, proven or not, because the list
    // is positional — a short list would shift a later argument's bound onto an
    // earlier one.
    let mut slots = Vec::with_capacity(c.args.len());
    let mut any = false;
    let mut int_args = Vec::new();
    for a in &mut c.args {
        let iv = eval(ctx, env, a, stamp);
        let is_int = a.ty.is_integer();
        if is_int {
            int_args.push(iv);
        }
        let proven = stamp && is_int && interval_proves_nonneg(iv, SRC_RANGE);
        if proven {
            ctx.mark_nonneg(a.id, iv);
            any = true;
        }
        slots.push(arg_slot(iv, proven));
    }
    if stamp {
        if any {
            c.effect.site_mut().arg_ranges = slots;
        } else if let Some(site) = c.effect.site.as_mut() {
            site.arg_ranges.clear();
        }
    }
    int_args
}

/// The slot for one call argument: the proven interval, or the default that
/// claims nothing.
fn arg_slot(iv: Interval, proven: bool) -> ProvenRange {
    if proven {
        ProvenRange::Proven(iv)
    } else {
        ProvenRange::Unknown
    }
}

/// State whether a narrowing cast keeps its operand's value.
///
/// `operand` is the interval this round proved for the value being narrowed and
/// `target` the value window of the cast's result type. The stamp is written only
/// when the interval is a real bound wholly inside that window: ⊥ is refused
/// explicitly, because [`Interval::le`] answers `true` for it (⊥ ⊑ everything)
/// and a contradiction left behind by a guard narrowing is a reachability claim,
/// not a proof that a value fits.
///
/// Written on every stamping round, including the negative answer: the interval
/// that justified a stamp may not survive a later HIR shape, and a `nsw` an
/// operand does not earn is undefined behaviour rather than a stale
/// optimisation.
///
/// That rewrite is scoped to **this pass's own verdict**. A witness proved from
/// a width premise (`relational`'s container bound, `length_narrowing`'s
/// accessor) is not something an interval round may refute: the interval domain
/// routes every field read and call result to ⊤ by construction, so its silence
/// about such a value carries no information at all. Clearing on that silence
/// would make the stamp depend on which pass ran last, and `nonneg_params`
/// re-runs the interpreter over a *subset* of bodies — so the answer would
/// differ per function for no reason a reader could reconstruct.
pub(super) fn narrowing_fit(c: &mut HirCastExpr, operand: Interval, target: Option<Interval>) {
    if !matches!(c.narrowing_fit.by, PassId::Lowering | PassId::Range) {
        return;
    }
    let fits = !operand.is_empty() && target.is_some_and(|t| operand.le(t));
    c.narrowing_fit = if fits {
        Stamped::new(
            NarrowingFit::SignedValue,
            PassId::Range,
            Reason::OperandIntervalFitsTarget,
        )
    } else {
        Stamped::default()
    };
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir::{ArithOp, HirExpr, HirExprKind, HirNodeId, HirType, ScalarSignedness};

    use super::*;

    fn division() -> HirArithBinary {
        let lit = |id: u32| {
            Box::new(HirExpr::new(
                HirNodeId::new(id),
                Span::dummy(),
                HirType::I64,
                HirExprKind::IntLiteral(1),
            ))
        };
        HirArithBinary {
            div: Default::default(),
            op: ArithOp::Div,
            lhs: lit(1),
            rhs: lit(2),
            unified_ty: HirType::I64,
            signedness: ScalarSignedness::Signed,
            exactness: Default::default(),
        }
    }

    #[test]
    fn test_div_operands_records_a_positive_divisor_under_the_guard_discharging_rule() {
        let mut b = division();
        div_operands(&mut b, Some((Interval::range(0, 9), Interval::range(1, 4))));
        let facts = b.div_facts();
        assert_eq!(*facts.lhs_range, ProvenRange::Proven(Interval::range(0, 9)));
        assert_eq!(facts.rhs_range.why, Reason::ProvenPositiveDivisorRange);
    }

    #[test]
    fn test_div_operands_records_a_zero_reaching_divisor_under_the_weaker_rule() {
        // `>= 0` leaves a zero divisor possible, so the reason must not be the
        // one a guard elision is allowed to rest on.
        let mut b = division();
        div_operands(&mut b, Some((Interval::range(0, 9), Interval::range(0, 4))));
        assert_eq!(b.div_facts().rhs_range.why, Reason::ProvenNonNegativeCount);
    }

    #[test]
    fn test_div_operands_unproven_round_claims_nothing() {
        let mut b = division();
        div_operands(&mut b, Some((Interval::range(0, 9), Interval::range(1, 4))));
        div_operands(&mut b, None);
        let facts = b.div_facts();
        assert_eq!(*facts.lhs_range, ProvenRange::Unknown);
        assert_eq!(*facts.rhs_range, ProvenRange::Unknown);
    }

    #[test]
    fn test_arg_slot_unproven_argument_holds_its_position_claiming_nothing() {
        // The failure this closes: a short list shifting a later argument's
        // bound onto an earlier one. An unproven slot keeps its place and says
        // `Unknown` rather than being dropped, so the indices after it do not
        // move.
        let unproven = arg_slot(Interval::range(0, 4), false);
        assert_eq!(unproven, ProvenRange::Unknown);

        let proven = arg_slot(Interval::range(0, 4), true);
        assert_eq!(proven, ProvenRange::Proven(Interval::range(0, 4)));
    }
}
