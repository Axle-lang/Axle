//! What an integer `+` `-` `*` or `neg` means when its result leaves the range
//! of its width, and whether the engine proved it never does.
//!
//! Carried by `HirArithBinary`; the meaning is written by lowering from
//! the operator or the intent method the source used, the fit by `axle_sema`'s
//! `arith_fit` consumers (the range interpreter, `loop_bounds_hoist`, and the
//! passes that synthesise arithmetic in range by construction); read by
//! codegen's arithmetic lowering, which picks one instruction per pair.

use serde::{Deserialize, Serialize};

use crate::stamp::Stamped;

/// What the source asked an integer operation to do when the exact result does
/// not fit its width.
///
/// Persisted: it is the program's meaning, not a proof. A stdlib body that wraps
/// on purpose (`hashCombine`) must keep wrapping after the metadata round trip.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
pub enum ArithOverflow {
    /// The operator itself (`+ - *`, unary `-`, `+=`, `++`). What it does when
    /// the exact result leaves the width is [`ArithOverflow::PLAIN_OPERATOR`]'s
    /// decision, read through [`OverflowSafety`] and nowhere else.
    #[default]
    Exact,
    /// `wrappingAdd` / `wrappingSub` / `wrappingMul` / `wrappingNeg`: the result
    /// is taken modulo `2^bits`.
    Wrapping,
    /// `saturatingAdd` / `saturatingSub` / `saturatingMul`: the result clamps to
    /// the nearest bound of the type.
    Saturating,
    /// `checkedAdd` / `checkedSub` / `checkedMul`: the result is `T | null`, null
    /// when the exact result does not fit.
    Reported,
}

/// What the plain operator does when the exact result leaves its width.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlainOverflow {
    /// The result is taken modulo `2^bits`.
    Wraps,
    /// The result is the exact one, or the program aborts. A reduction pays for
    /// it with its vectorisation, since the abort sits in the loop body.
    Traps,
}

impl ArithOverflow {
    /// The language's policy for `+ - *`, unary `-`, `+= -= *=` and `++ --`.
    ///
    /// The one switch: the predicates passes ask (`OverflowSafety::can_trap`,
    /// `permits_modular_rewrite`) and codegen's instruction table both read it,
    /// so changing it changes the compiler consistently. Wrapping is the policy:
    /// a trapping plain operation keeps its abort inside a reduction's loop body,
    /// which blocks vectorisation.
    pub const PLAIN_OPERATOR: PlainOverflow = PlainOverflow::Wraps;

    /// Whether the node is the plain operator (`a + b`). A constant evaluator
    /// folds only that meaning: a wrapping, clamping or reporting node states
    /// what a result outside the width means, and folding it as the plain
    /// operator would misreport it.
    pub fn is_the_operator(self) -> bool {
        matches!(self, ArithOverflow::Exact)
    }
}

/// The engine's verdict on one operation: does the exact result stay inside the
/// window of its type?
///
/// Not persisted: a proof is made against one body's flow, and a serialised
/// template is monomorphised into a numbering the proof was never made against.
/// The type derives the serde traits only because [`Stamped`] asks for them;
/// [`OverflowSafety::fit`] is `#[serde(skip)]`, so no blob ever holds a value.
///
/// # Which way "conservative" runs
///
/// [`ArithFit::Unproven`] keeps the overflow check. It costs a compare and a
/// branch per evaluation and protects every operation no analysis reached;
/// [`ArithFit::Proven`] removes the check, so only a pass that owns a proof, or
/// that builds the operation in range by construction, may write it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum ArithFit {
    /// Nothing shown: the check stays.
    #[default]
    Unproven,
    /// The exact result lies inside the window for every reachable operand: the
    /// operation lowers to the flagged instruction (`nsw` / `nuw`), no check.
    Proven,
    /// [`ArithFit::Proven`], and the exact result also lies inside the unsigned
    /// window of the width (both operands non-negative, result non-negative), so
    /// a signed operation carries `nuw` beside `nsw`. Only a pass that proved the
    /// operand signs may write it.
    ProvenBothWays,
}

impl ArithFit {
    /// Whether the exact result is proven to stay inside the window of the
    /// operation's own signedness.
    pub fn is_proven(self) -> bool {
        match self {
            ArithFit::Unproven => false,
            ArithFit::Proven | ArithFit::ProvenBothWays => true,
        }
    }

    /// Whether `self` is a strictly stronger claim than `other`: both-ways
    /// beats proven, and any proof beats none. An equal claim is not stronger.
    fn outranks(self, other: ArithFit) -> bool {
        match (self, other) {
            (ArithFit::ProvenBothWays, ArithFit::Unproven | ArithFit::Proven)
            | (ArithFit::Proven, ArithFit::Unproven) => true,
            (ArithFit::Unproven, _)
            | (ArithFit::Proven, ArithFit::Proven | ArithFit::ProvenBothWays)
            | (ArithFit::ProvenBothWays, ArithFit::ProvenBothWays) => false,
        }
    }
}

impl Stamped<ArithFit> {
    /// The merge rule of an arithmetic fit: the candidate replaces the held stamp
    /// only when its claim is strictly stronger, so an equal claim leaves the
    /// attribution with the pass that made it first.
    fn stronger_claim_supersedes(held: &Self, candidate: &Self) -> bool {
        candidate.value.outranks(held.value)
    }
}

/// The overflow semantics of one integer operation and the proof discharging
/// its check, grouped because codegen reads the pair at one emission site.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub struct OverflowSafety {
    /// What the source meant.
    pub meaning: ArithOverflow,
    /// What the engine proved. Written through [`Self::set_fit`] only.
    #[serde(skip)]
    pub fit: Stamped<ArithFit>,
}

impl OverflowSafety {
    /// An operation written with `meaning` and no proof yet.
    pub fn of(meaning: ArithOverflow) -> Self {
        OverflowSafety {
            meaning,
            fit: Stamped::default(),
        }
    }

    /// Records the engine's verdict with the provenance of the pass that
    /// concluded it. The only door that writes [`Self::fit`].
    ///
    /// Keeps the stronger claim: a verdict that is not strictly stronger than
    /// the one held is dropped, so a pass that re-reads a node never narrows a
    /// both-ways proof, and a proof keeps the attribution of the pass that made
    /// it. A refusal (`Unproven`) is never written over anything: silence from
    /// one analysis says nothing about another's proof.
    pub fn set_fit(&mut self, fit: Stamped<ArithFit>) {
        self.fit = self
            .fit
            .merged_with(fit, Stamped::<ArithFit>::stronger_claim_supersedes);
    }

    /// Whether the operation is proven never to leave its window, so a
    /// no-overflow flag is sound on it.
    ///
    /// Only an [`ArithOverflow::Exact`] operation can be proven: a wrapping,
    /// saturating or reporting one has a defined result outside the window and
    /// its flagged form would turn that result into `poison`.
    pub fn is_proven_exact(&self) -> bool {
        match self.meaning {
            ArithOverflow::Exact => self.fit.value.is_proven(),
            ArithOverflow::Wrapping | ArithOverflow::Saturating | ArithOverflow::Reported => false,
        }
    }

    /// Whether evaluating the operation can abort the program: under a policy
    /// that traps, a plain operation no analysis proved to stay inside its
    /// window. A wrapping, saturating or reporting one always has a result, and
    /// a proven one never leaves the window.
    pub fn can_trap(&self) -> bool {
        self.can_trap_under(ArithOverflow::PLAIN_OPERATOR)
    }

    /// [`Self::can_trap`] under an explicit `policy` rather than the language's.
    pub fn can_trap_under(&self, policy: PlainOverflow) -> bool {
        match (self.meaning, policy) {
            (ArithOverflow::Exact, PlainOverflow::Traps) => !self.is_proven_exact(),
            (ArithOverflow::Exact, PlainOverflow::Wraps)
            | (
                ArithOverflow::Wrapping | ArithOverflow::Saturating | ArithOverflow::Reported,
                PlainOverflow::Traps | PlainOverflow::Wraps,
            ) => false,
        }
    }

    /// Whether a rewrite into a modular equivalent (a shift for a power-of-two
    /// product, a sum folded into a product) keeps the operation's result.
    ///
    /// Holds for a wrapping operation, which is modular by definition, for a
    /// plain one under a wrapping policy, and for one proven never to leave its
    /// window, where modular and exact agree. It fails for an unproven plain
    /// operation under a trapping policy (the rewrite would drop its trap) and
    /// for a saturating or reporting one (the rewrite would drop the clamp or
    /// the null).
    pub fn permits_modular_rewrite(&self) -> bool {
        self.permits_modular_rewrite_under(ArithOverflow::PLAIN_OPERATOR)
    }

    /// [`Self::permits_modular_rewrite`] under an explicit `policy` rather than
    /// the language's.
    pub fn permits_modular_rewrite_under(&self, policy: PlainOverflow) -> bool {
        match (self.meaning, policy) {
            (ArithOverflow::Wrapping, PlainOverflow::Traps | PlainOverflow::Wraps)
            | (ArithOverflow::Exact, PlainOverflow::Wraps) => true,
            (ArithOverflow::Exact, PlainOverflow::Traps) => self.is_proven_exact(),
            (
                ArithOverflow::Saturating | ArithOverflow::Reported,
                PlainOverflow::Traps | PlainOverflow::Wraps,
            ) => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stamp::{PassId, Reason};

    #[test]
    fn test_overflow_safety_default_keeps_the_check() {
        let s = OverflowSafety::default();
        assert_eq!(s.meaning, ArithOverflow::Exact);
        assert!(!s.is_proven_exact());
    }

    #[test]
    fn test_overflow_safety_set_fit_proves_an_exact_operation() {
        let mut s = OverflowSafety::default();
        s.set_fit(Stamped::new(
            ArithFit::Proven,
            PassId::ArithFit,
            Reason::OperandsFitTheWindow,
        ));
        assert!(s.is_proven_exact());
    }

    fn stamp(fit: ArithFit, by: PassId, why: Reason) -> Stamped<ArithFit> {
        Stamped::new(fit, by, why)
    }

    #[test]
    fn test_overflow_safety_set_fit_never_narrows_a_both_ways_proof() {
        let mut s = OverflowSafety::default();
        s.set_fit(stamp(
            ArithFit::ProvenBothWays,
            PassId::LoopBoundsHoist,
            Reason::HoistedPrecheck,
        ));
        s.set_fit(stamp(
            ArithFit::Proven,
            PassId::ArithFit,
            Reason::OperandsFitTheWindow,
        ));
        assert_eq!(s.fit.value, ArithFit::ProvenBothWays);
        assert_eq!(s.fit.by, PassId::LoopBoundsHoist);
    }

    #[test]
    fn test_overflow_safety_set_fit_keeps_the_attribution_of_an_equal_proof() {
        let mut s = OverflowSafety::default();
        s.set_fit(stamp(
            ArithFit::Proven,
            PassId::LoopBoundsHoist,
            Reason::HoistedPrecheck,
        ));
        s.set_fit(stamp(
            ArithFit::Proven,
            PassId::ArithFit,
            Reason::OperandsFitTheWindow,
        ));
        assert_eq!(s.fit.by, PassId::LoopBoundsHoist);
        assert_eq!(s.fit.why, Reason::HoistedPrecheck);
    }

    #[test]
    fn test_overflow_safety_set_fit_strengthens_a_proof_and_ignores_a_refusal() {
        let mut s = OverflowSafety::default();
        s.set_fit(stamp(
            ArithFit::Proven,
            PassId::ArithFit,
            Reason::OperandsFitTheWindow,
        ));
        s.set_fit(stamp(
            ArithFit::ProvenBothWays,
            PassId::LoopBoundsHoist,
            Reason::HoistedPrecheck,
        ));
        assert_eq!(s.fit.value, ArithFit::ProvenBothWays);
        s.set_fit(stamp(
            ArithFit::Unproven,
            PassId::ArithFit,
            Reason::OperandsFitTheWindow,
        ));
        assert_eq!(s.fit.value, ArithFit::ProvenBothWays);
    }

    #[test]
    fn test_overflow_safety_can_trap_under_each_policy() {
        let plain = OverflowSafety::default();
        assert!(plain.can_trap_under(PlainOverflow::Traps));
        assert!(!plain.can_trap_under(PlainOverflow::Wraps));
        let mut proven = OverflowSafety::default();
        proven.set_fit(stamp(
            ArithFit::Proven,
            PassId::ArithFit,
            Reason::OperandsFitTheWindow,
        ));
        assert!(!proven.can_trap_under(PlainOverflow::Traps));
        let saturating = OverflowSafety::of(ArithOverflow::Saturating);
        assert!(!saturating.can_trap_under(PlainOverflow::Traps));
    }

    #[test]
    fn test_overflow_safety_permits_modular_rewrite_under_each_policy() {
        let plain = OverflowSafety::default();
        assert!(!plain.permits_modular_rewrite_under(PlainOverflow::Traps));
        assert!(plain.permits_modular_rewrite_under(PlainOverflow::Wraps));
        let saturating = OverflowSafety::of(ArithOverflow::Saturating);
        assert!(!saturating.permits_modular_rewrite_under(PlainOverflow::Wraps));
    }

    #[test]
    fn test_overflow_safety_wrapping_is_never_proven_exact() {
        let mut s = OverflowSafety::of(ArithOverflow::Wrapping);
        s.set_fit(Stamped::new(
            ArithFit::Proven,
            PassId::ArithFit,
            Reason::OperandsFitTheWindow,
        ));
        assert!(!s.is_proven_exact());
    }

    #[test]
    fn test_overflow_safety_round_trip_drops_the_fit_and_keeps_the_meaning() {
        let cfg = bincode::config::standard();
        let mut s = OverflowSafety::of(ArithOverflow::Wrapping);
        s.set_fit(Stamped::new(
            ArithFit::Proven,
            PassId::ArithFit,
            Reason::OperandsFitTheWindow,
        ));
        let bytes = bincode::serde::encode_to_vec(s, cfg).expect("encode");
        let (back, _): (OverflowSafety, usize) =
            bincode::serde::decode_from_slice(&bytes, cfg).expect("decode");
        assert_eq!(back.meaning, ArithOverflow::Wrapping);
        assert_eq!(back.fit, Stamped::default());
    }
}
