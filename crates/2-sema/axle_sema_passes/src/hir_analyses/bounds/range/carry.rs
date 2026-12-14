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
//! of [`axle_hir::program::HirProgram::nonneg_values`] read an entry as a proof without
//! re-deciding whether it is one.

use axle_common::IntKind;
use axle_hir_core::ops::{ArithOp, CompoundOp, IncDecOp, UnaryOp};
use axle_hir_core::stamp::{PassId, Reason, Stamped};
use axle_hir_core::verdict::{ArithFit, OverflowSafety, ProvenRange};
use axle_interval::arith_fit::{
    arith_verdict, value_verdict, ArithKind, ArithObligation, FitVerdict, ValueObligation, Window,
};
use axle_interval::Interval;

use axle_hir::expr::{
    HirArithBinary, HirCallExpr, HirCastExpr, HirCompoundExpr, HirIncDecExpr, HirUnaryExpr,
};

use crate::hir_analyses::nonneg_facts::{interval_proves_nonneg, SRC_RANGE};
use crate::hir_analyses::range::env::Env;
use crate::hir_analyses::range::eval::eval;
use crate::hir_analyses::range::{RangeCtx, RangeMode};

/// State what this round proved about a division's two operands.
///
/// Each operand is stated on its own: `Some(interval)` when it is proven
/// non-negative, `None` otherwise. Codegen picks the unsigned form only when
/// both are, and drops the `INT_MIN / -1` clause of the signed guard when either
/// is, so a one-sided proof is a fact the node must carry.
///
/// Both bounds are stated under the non-negativity rule. The stronger fact —
/// that the divisor is `>= 1` — has a single owner, the node's `DivGuard`
/// (written by [`crate::hir_analyses::div_guard`] for a literal divisor and
/// [`crate::hir_analyses::positive_range`] for a proven interval). Stating a
/// positivity *reason* here as well would put one conclusion on a second carrier
/// that codegen never reads for the guard, free to fall out of step with the
/// `DivGuard` beside it.
pub(super) fn div_operands(
    b: &mut HirArithBinary,
    dividend: Option<Interval>,
    divisor: Option<Interval>,
) {
    // Nothing proven this round; only an allocated plan can hold a stale
    // claim, and allocating one to write the default into would defeat the
    // point of boxing it.
    if dividend.is_none() && divisor.is_none() && b.div.is_none() {
        return;
    }
    let facts = b.div_mut();
    facts.set_lhs_range(operand_claim(dividend));
    facts.set_rhs_range(operand_claim(divisor));
}

/// Ask the window engine whether an integer `+ - *` stays inside its type, from
/// the operand intervals this round proved, and state a proof on the node.
///
/// Only a [`ArithFit::Proven`] verdict is written, never the refusal: the same
/// field is also written by `loop_bounds_hoist` and by the passes that build
/// arithmetic in range, and this round's silence — an interval domain sends every
/// field read and call result to ⊤ — says nothing about theirs. A node's own
/// `meaning` is untouched: only an [`axle_hir_core::verdict::ArithOverflow::Exact`] node reads
/// the verdict.
pub(super) fn arith_fit(b: &mut HirArithBinary, operands: (Interval, Interval)) {
    let Some(kind) = b.unified_ty.int_kind() else {
        return;
    };
    let op = match b.op {
        ArithOp::Add => ArithKind::Add,
        ArithOp::Sub => ArithKind::Sub,
        ArithOp::Mul => ArithKind::Mul,
        ArithOp::Div | ArithOp::Mod => return,
    };
    stamp_fit(&mut b.exactness, kind, op, operands);
}

/// The same question for `target += v`, `-=` and `*=`: `current` is the
/// interval the target holds before the update and `value` the one added,
/// taken away or multiplied in. `slot_kind` is the integer width of the slot,
/// `None` for a float, a vector or an unmodelled type. A `/=`, `%=` and a
/// bitwise compound have no overflow check and state nothing.
pub(super) fn compound_fit(
    c: &mut HirCompoundExpr,
    slot_kind: Option<IntKind>,
    current: Interval,
    value: Interval,
) {
    let Some(kind) = slot_kind else {
        return;
    };
    let op = match c.op {
        CompoundOp::Arith(ArithOp::Add) => ArithKind::Add,
        CompoundOp::Arith(ArithOp::Sub) => ArithKind::Sub,
        CompoundOp::Arith(ArithOp::Mul) => ArithKind::Mul,
        CompoundOp::Arith(ArithOp::Div | ArithOp::Mod) | CompoundOp::Bit(_) => return,
    };
    stamp_fit(&mut c.exactness, kind, op, (current, value));
}

/// The same question for `++` and `--`, whose step is the constant one:
/// `current` is the interval the target holds before the step.
pub(super) fn inc_dec_fit(d: &mut HirIncDecExpr, slot_kind: Option<IntKind>, current: Interval) {
    let Some(kind) = slot_kind else {
        return;
    };
    let op = match d.op {
        IncDecOp::PreInc | IncDecOp::PostInc => ArithKind::Add,
        IncDecOp::PreDec | IncDecOp::PostDec => ArithKind::Sub,
    };
    stamp_fit(&mut d.exactness, kind, op, (current, Interval::constant(1)));
}

/// The same question for unary `-x`: it leaves the window only at the minimum
/// of a signed width. `!` and `~` have no overflow check and state nothing.
pub(super) fn neg_fit(u: &mut HirUnaryExpr, operand_kind: Option<IntKind>, operand: Interval) {
    let Some(kind) = operand_kind else {
        return;
    };
    match u.op {
        UnaryOp::Neg => {}
        UnaryOp::LogicalNot | UnaryOp::BitNot => return,
    }
    // The right operand of a negation's obligation is ignored by the engine.
    stamp_fit(
        &mut u.exactness,
        kind,
        ArithKind::Neg,
        (operand, Interval::empty()),
    );
}

/// Write the window engine's verdict for one operation onto its
/// [`OverflowSafety`]: the single door the four operation shapes share, so the
/// "only a proof is written" rule is stated once. The strength rule is
/// [`OverflowSafety::set_fit`]'s.
fn stamp_fit(
    exactness: &mut OverflowSafety,
    kind: IntKind,
    op: ArithKind,
    operands: (Interval, Interval),
) {
    let (lhs, rhs) = operands;
    let obligation = ArithObligation {
        op,
        lhs,
        rhs,
        window: Window::of_kind(kind),
    };
    match arith_verdict(&obligation) {
        FitVerdict::Proven => {
            exactness.set_fit(Stamped::new(
                proven_fit(kind, op, operands),
                PassId::ArithFit,
                Reason::OperandsFitTheWindow,
            ));
        }
        FitVerdict::Unproven => {}
    }
}

/// The strength of a proven sum or difference: a signed one whose operands and
/// result are all non-negative is inside the unsigned window too, so it may
/// carry `nuw` beside `nsw`. A product has no flag to strengthen.
fn proven_fit(kind: IntKind, op: ArithKind, operands: (Interval, Interval)) -> ArithFit {
    let (lhs, rhs) = operands;
    let result = match op {
        ArithKind::Add => lhs.add(rhs),
        ArithKind::Sub => lhs.sub(rhs),
        ArithKind::Mul | ArithKind::Neg => return ArithFit::Proven,
    };
    let proves_nonneg = |interval: Interval| interval_proves_nonneg(interval, SRC_RANGE);
    let both_ways =
        kind.is_signed() && proves_nonneg(lhs) && proves_nonneg(rhs) && proves_nonneg(result);
    match both_ways {
        true => ArithFit::ProvenBothWays,
        false => ArithFit::Proven,
    }
}

/// What one division operand's proof states on the node.
///
/// The claim is the non-negativity rule's, so an interval that does not prove
/// it is stated as nothing: the node would otherwise carry a bound under a
/// `Reason` that says the opposite, and no existing `Reason` names a signed
/// bound. Callers pass only intervals that prove it, so the refusal is the
/// door's own guard rather than a path a program reaches.
fn operand_claim(proven: Option<Interval>) -> Stamped<ProvenRange> {
    match proven {
        Some(interval) if interval_proves_nonneg(interval, SRC_RANGE) => Stamped::new(
            ProvenRange::Proven(interval),
            PassId::Range,
            Reason::ProvenNonNegativeCount,
        ),
        Some(_) | None => Stamped::conservative(ProvenRange::Unknown),
    }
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
/// ([`axle_hir::program::HirReturnBound`]). A non-integer argument contributes nothing
/// rather than an unprovable ⊤: a `HashMap` receiver has no interval, and counting
/// one would refuse every call that takes an object. Collected on the fixpoint pass
/// as well as the stamping one, deliberately — a premise that held only while
/// stamping would give the two passes different intervals for the same node.
pub(super) fn call_args(
    ctx: &RangeCtx,
    env: &mut Env,
    c: &mut HirCallExpr,
    mode: RangeMode,
) -> Vec<Interval> {
    // A slot is minted for **every** argument, proven or not, because the list
    // is positional — a short list would shift a later argument's bound onto an
    // earlier one.
    let mut slots = Vec::with_capacity(c.args.len());
    let mut any = false;
    let mut int_args = Vec::new();
    for a in &mut c.args {
        let iv = eval(ctx, env, a, mode);
        let kind = a.ty.int_kind();
        if kind.is_some() {
            int_args.push(iv);
        }
        let proven = mode.stamps() && kind.is_some() && interval_proves_nonneg(iv, SRC_RANGE);
        if proven {
            ctx.mark_nonneg(a.id, iv);
            any = true;
        }
        slots.push(arg_slot(iv, proven.then_some(kind).flatten()));
    }
    if mode.stamps() {
        if any {
            c.effect.site_mut().arg_ranges = slots;
        } else if let Some(site) = c.effect.site.as_mut() {
            site.arg_ranges.clear();
        }
    }
    int_args
}

/// The slot for one call argument: the interval proven for an argument of
/// integer type `proven_kind`, clamped to that type's window, or the default
/// that claims nothing when `proven_kind` is `None`.
///
/// The clamp is why a consumer stating the bound at the argument's width never
/// meets one the width cannot hold: the analysis models the mathematical
/// integer, and `[0, 300]` proven for a `u8` is `[0, 255]` for the value.
fn arg_slot(iv: Interval, proven_kind: Option<IntKind>) -> ProvenRange {
    match proven_kind {
        Some(kind) => ProvenRange::Proven(iv).clamped_to(kind),
        None => ProvenRange::Unknown,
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
/// a width premise (`relational`'s container bound) is not something an interval
/// round may refute: the interval domain routes every field read and call result
/// to ⊤ by construction, so its silence about such a value carries no
/// information at all. Clearing on that silence
/// would make the stamp depend on which pass ran last, and `nonneg_params`
/// re-runs the interpreter over a *subset* of bodies — so the answer would
/// differ per function for no reason a reader could reconstruct.
pub(super) fn narrowing_fit(c: &mut HirCastExpr, operand: Interval, target: Option<Interval>) {
    // The verdict is the kernel's window obligation, the one engine every
    // conversion check asks, so `⊥` proves nothing here as it does there.
    let fits = match target {
        Some(Interval::Range { lo, hi }) => {
            let obligation = ValueObligation {
                value: operand,
                window: Window { lo, hi },
            };
            value_verdict(&obligation) == FitVerdict::Proven
        }
        Some(Interval::Empty) | None => false,
    };
    c.settle_value_fit(fits);
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::HirNodeId;
    use axle_hir_core::ops::{ArithOp, CastKind};
    use axle_hir_core::ty::{HirType, ScalarSignedness};
    use axle_hir_core::verdict::NarrowingFit;

    use axle_hir::expr::{HirExpr, HirExprKind};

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
    fn test_div_operands_states_the_divisor_bound_under_the_nonneg_rule() {
        let mut b = division();
        div_operands(
            &mut b,
            Some(Interval::range(0, 9)),
            Some(Interval::range(1, 4)),
        );
        let facts = b.div_facts();
        assert_eq!(*facts.lhs_range, ProvenRange::Proven(Interval::range(0, 9)));
        assert_eq!(*facts.rhs_range, ProvenRange::Proven(Interval::range(1, 4)));
        assert_eq!(facts.rhs_range.why, Reason::ProvenNonNegativeCount);
    }

    #[test]
    fn test_div_operands_does_not_distinguish_a_positive_divisor_from_a_nonneg_one() {
        // `>= 1` and `>= 0` get the same reason here: the positivity fact is
        // owned by the node's `DivGuard`, so this writer must not infer it into
        // a second carrier free to fall out of step with the guard.
        let mut positive = division();
        div_operands(
            &mut positive,
            Some(Interval::range(0, 9)),
            Some(Interval::range(1, 4)),
        );
        let mut zero_reaching = division();
        div_operands(
            &mut zero_reaching,
            Some(Interval::range(0, 9)),
            Some(Interval::range(0, 4)),
        );
        assert_eq!(
            positive.div_facts().rhs_range.why,
            zero_reaching.div_facts().rhs_range.why
        );
        assert_eq!(
            positive.div_facts().rhs_range.why,
            Reason::ProvenNonNegativeCount
        );
    }

    /// The reason says "bounded below by zero"; an interval reaching below it
    /// must not be stamped under that label. Hand-built: the real caller filters
    /// to non-negative intervals, so this pins the door's own guard.
    #[test]
    fn test_div_operands_interval_below_zero_is_not_labelled_nonnegative() {
        let mut b = division();
        div_operands(
            &mut b,
            Some(Interval::range(-5, 9)),
            Some(Interval::range(-3, -1)),
        );
        let facts = b.div_facts();
        assert_eq!(*facts.lhs_range, ProvenRange::Unknown);
        assert_eq!(*facts.rhs_range, ProvenRange::Unknown);
        assert_ne!(facts.lhs_range.why, Reason::ProvenNonNegativeCount);
        assert_ne!(facts.rhs_range.why, Reason::ProvenNonNegativeCount);
    }

    #[test]
    fn test_div_operands_unproven_round_claims_nothing() {
        let mut b = division();
        div_operands(
            &mut b,
            Some(Interval::range(0, 9)),
            Some(Interval::range(1, 4)),
        );
        div_operands(&mut b, None, None);
        let facts = b.div_facts();
        assert_eq!(*facts.lhs_range, ProvenRange::Unknown);
        assert_eq!(*facts.rhs_range, ProvenRange::Unknown);
    }

    #[test]
    fn test_div_operands_states_a_one_sided_proof_on_its_own_operand() {
        let mut dividend_only = division();
        div_operands(&mut dividend_only, Some(Interval::range(0, 9)), None);
        assert_eq!(
            *dividend_only.div_facts().lhs_range,
            ProvenRange::Proven(Interval::range(0, 9))
        );
        assert_eq!(*dividend_only.div_facts().rhs_range, ProvenRange::Unknown);
        let mut divisor_only = division();
        div_operands(&mut divisor_only, None, Some(Interval::range(1, 4)));
        assert_eq!(*divisor_only.div_facts().lhs_range, ProvenRange::Unknown);
        assert_eq!(
            *divisor_only.div_facts().rhs_range,
            ProvenRange::Proven(Interval::range(1, 4))
        );
    }

    fn truncation_to_i32() -> HirCastExpr {
        HirCastExpr {
            expr: Box::new(HirExpr::new(
                HirNodeId::new(1),
                Span::dummy(),
                HirType::I64,
                HirExprKind::IntLiteral(0),
            )),
            to: HirType::I32,
            kind: CastKind::IntTruncation,
            narrowing_fit: Stamped::default(),
            signedness: ScalarSignedness::Signed,
        }
    }

    fn i32_window() -> Option<Interval> {
        Some(Interval::range(i128::from(i32::MIN), i128::from(i32::MAX)))
    }

    fn fit_of(operand: Interval) -> NarrowingFit {
        let mut cast = truncation_to_i32();
        narrowing_fit(&mut cast, operand, i32_window());
        cast.narrowing_fit.value
    }

    #[test]
    fn test_narrowing_fit_operand_up_to_i32_max_is_a_signed_value() {
        assert_eq!(
            fit_of(Interval::range(0, i128::from(i32::MAX))),
            NarrowingFit::SignedValue
        );
    }

    #[test]
    fn test_narrowing_fit_operand_one_past_i32_max_is_unproven() {
        assert_eq!(
            fit_of(Interval::range(0, i128::from(i32::MAX) + 1)),
            NarrowingFit::Unknown
        );
    }

    #[test]
    fn test_narrowing_fit_negative_operand_inside_the_window_is_a_signed_value() {
        assert_eq!(fit_of(Interval::constant(-1)), NarrowingFit::SignedValue);
        assert_eq!(
            fit_of(Interval::range(i128::from(i32::MIN), 0)),
            NarrowingFit::SignedValue
        );
    }

    #[test]
    fn test_narrowing_fit_operand_one_below_i32_min_is_unproven() {
        assert_eq!(
            fit_of(Interval::range(i128::from(i32::MIN) - 1, 0)),
            NarrowingFit::Unknown
        );
    }

    #[test]
    fn test_narrowing_fit_unbounded_and_empty_operands_are_unproven() {
        assert_eq!(fit_of(Interval::top()), NarrowingFit::Unknown);
        assert_eq!(fit_of(Interval::Empty), NarrowingFit::Unknown);
    }

    #[test]
    fn test_narrowing_fit_target_without_a_window_is_unproven() {
        let mut cast = truncation_to_i32();
        narrowing_fit(&mut cast, Interval::constant(0), None);
        assert_eq!(cast.narrowing_fit.value, NarrowingFit::Unknown);
    }

    /// A verdict this pass wrote earlier is withdrawn when the interval no longer
    /// fits: an `nsw` the operand does not earn is undefined behaviour.
    #[test]
    fn test_narrowing_fit_withdraws_its_own_stale_verdict() {
        let mut cast = truncation_to_i32();
        narrowing_fit(&mut cast, Interval::range(0, 10), i32_window());
        assert_eq!(cast.narrowing_fit.value, NarrowingFit::SignedValue);
        narrowing_fit(&mut cast, Interval::top(), i32_window());
        assert_eq!(cast.narrowing_fit.value, NarrowingFit::Unknown);
    }

    /// The width premise `relational` proves from a container size is not this
    /// pass's to refute: the interval domain reads a field or call result as ⊤,
    /// and its silence about such a value says nothing.
    #[test]
    fn test_narrowing_fit_keeps_a_verdict_another_pass_proved() {
        let mut cast = truncation_to_i32();
        cast.refine_width_fit();
        narrowing_fit(&mut cast, Interval::top(), i32_window());
        assert_eq!(cast.narrowing_fit.value, NarrowingFit::SignedValue);
        assert_eq!(cast.narrowing_fit.by, PassId::Relational);
    }

    #[test]
    fn test_arg_slot_unproven_argument_holds_its_position_claiming_nothing() {
        // The failure this closes: a short list shifting a later argument's
        // bound onto an earlier one. An unproven slot keeps its place and says
        // `Unknown` rather than being dropped, so the indices after it do not
        // move.
        let unproven = arg_slot(Interval::range(0, 4), None);
        assert_eq!(unproven, ProvenRange::Unknown);

        let proven = arg_slot(Interval::range(0, 4), Some(IntKind::U8));
        assert_eq!(proven, ProvenRange::Proven(Interval::range(0, 4)));
    }

    #[test]
    fn test_arg_slot_wider_than_the_argument_type_is_clamped_to_its_window() {
        // `[0, 300]` over a `u8` argument: the value cannot exceed 255, and a
        // consumer stating the bound at eight bits must never be handed 300.
        let slot = arg_slot(Interval::range(0, 300), Some(IntKind::U8));
        assert_eq!(slot, ProvenRange::Proven(Interval::range(0, 255)));
    }
}
