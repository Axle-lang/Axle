//! What codegen must emit around an integer `Div` / `Mod`. A float division
//! carries none of it: it follows IEEE-754 and has no guard.
//!
//! Carried by `HirArithBinary`; written by `axle_sema`'s divisor
//! analyses, read by codegen's arithmetic lowering.

use serde::{Deserialize, Serialize};

use super::ProvenRange;
use crate::stamp::Stamped;

/// Everything the division lowering needs about one `Div` / `Mod` beyond its
/// operands: the guard plan, and what an interval proof established about each
/// operand.
///
/// Grouped rather than spread as three sibling fields (CONV-014) because they
/// are read together at one emission site. [`Self::guard`] is the sole carrier
/// of the positivity fact — the one a lowered division elides its UB guard on —
/// while the operand ranges answer a different question, the signedness the
/// operation lowers to.
///
/// # Why a node field and not a program-level set
///
/// Keyed by node id in a side table, the guard fact does not survive a clone:
/// inlining a body into a call site and instantiating a generic template both
/// renumber the nodes they copy, so the clone's division either loses its plan
/// (a kept guard — harmless) or inherits an entry minted for an unrelated node
/// (a **dropped** guard on a division that can fault — undefined behaviour). A
/// field is copied with the node, so the plan and the operation cannot separate.
///
/// # Persistence and storage
///
/// Not persisted by the payload that carries it: `HirArithBinary::div` is
/// `#[serde(skip)]`, so a metadata blob holds no plan, the proof is rebuilt every
/// compilation, and the default keeps every guard. The value itself does
/// serialise standalone — [`Self::guard`] survives a round trip, the two operand
/// ranges do not — so a payload that stopped skipping the field would carry the
/// guard. A `HirArithBinary` carries it boxed and absent by default, since
/// only `Div` and `Mod` ever use it while the payload sits on every `+ - *`;
/// `None` and "every guard kept, nothing proved" are the same statement.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct DivFacts {
    /// What must be emitted around the operation.
    pub guard: Stamped<DivGuard>,
    /// What the interval analysis proved about the dividend.
    ///
    /// Not persisted: an interval is proved against one body's flow, and a
    /// serialised template body is monomorphised into a numbering that proof was
    /// never made against. A fresh compilation re-proves it, and until it does
    /// the default withholds every claim.
    #[serde(skip)]
    pub lhs_range: Stamped<ProvenRange>,
    /// What the interval analysis proved about the divisor. Not persisted, for
    /// the reason given on [`Self::lhs_range`].
    ///
    /// States only that the divisor is non-negative — the sign the signedness
    /// choice reads. Whether it is bounded below by one, so the UB guard is dead,
    /// is [`Self::guard`]'s answer alone, so the two cannot say different things
    /// about one division.
    #[serde(skip)]
    pub rhs_range: Stamped<ProvenRange>,
}

impl DivFacts {
    /// Records the plan a pass concluded, with that pass's provenance. The only
    /// door that writes [`Self::guard`].
    ///
    /// A plan equal to the one held is dropped: a pass that re-derives a value
    /// another pass established adds no proof, and rewriting would hand the
    /// credit (and the `Reason`) to the pass that merely agreed. The provenance
    /// stays with whoever first established the value; a fusion of two halves
    /// that changes the value is attributed to the half that completed it.
    pub fn set_guard(&mut self, plan: Stamped<DivGuard>) {
        if *plan != *self.guard {
            self.guard = plan;
        }
    }

    /// Records what the interval analysis proved about the dividend. The only
    /// door that writes [`Self::lhs_range`].
    ///
    /// Written whole, including the "nothing proven" default: the analysis
    /// restates the claim every round, and a bound an earlier HIR shape
    /// justified must not outlive it.
    pub fn set_lhs_range(&mut self, claim: Stamped<ProvenRange>) {
        self.lhs_range = claim;
    }

    /// Records what the interval analysis proved about the divisor. The only
    /// door that writes [`Self::rhs_range`]; written whole, as
    /// [`Self::set_lhs_range`] is.
    pub fn set_rhs_range(&mut self, claim: Stamped<ProvenRange>) {
        self.rhs_range = claim;
    }
}

/// The guard-and-instruction plan for one integer division or remainder.
///
/// A signed `sdiv` / `srem` has two ways to fault — a zero divisor, and
/// `INT_MIN / -1`, whose quotient is not representable — and one way to be
/// slow, the hardware `idiv` in a loop body. Both questions are answered about
/// the same operand, by analyses that must agree, so they are one fact with one
/// carrier rather than two set memberships whose four combinations no one names.
///
/// # Which way "conservative" runs
///
/// [`DivGuard::Checked`] keeps both guards and the hardware instruction. It
/// protects against undefined behaviour on a divisor an analysis could not
/// bound, and it costs a compare, a branch and a slow instruction per
/// evaluation. Every other variant is an optimisation that a wrong proof turns
/// into UB, so nothing outside a pass that owns a proof may write one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum DivGuard {
    /// Both the `divisor == 0` and the `INT_MIN / -1` guards are emitted, and
    /// the division is the hardware `idiv`. Correct for every divisor, optimal
    /// for none — the default, and what an un-run analysis leaves behind.
    #[default]
    Checked,
    /// The divisor is proven `>= 1`, so neither guard can fire and both are
    /// dropped; the instruction stays the hardware `idiv`.
    ///
    /// The proof has to cover every operation that can move the local: a
    /// `wrappingAdd` wraps, and a plain `+` does what
    /// `ArithOverflow::PLAIN_OPERATOR` says, so "a local initialised to a
    /// positive literal and only ever incremented" does **not** imply the local
    /// stays positive: it can wrap to `-1` and reach the `INT_MIN / -1` fault the
    /// guard was there to catch.
    ProvenPositiveDivisor,
    /// The divisor is loop-invariant and the operation sits inside a loop, so
    /// the reciprocal is computed once in the preheader and the body keeps a
    /// multiply. Loop-invariance says nothing about the divisor's sign, so both
    /// guards remain.
    MagicMultiplyInvariant,
    /// Both proofs hold: the divisor is loop-invariant **and** proven `>= 1`.
    /// A multiply in the body, and no guard around it.
    MagicMultiplyProvenPositive,
}

impl DivGuard {
    /// Whether the `divisor == 0` guard must still be emitted.
    ///
    /// A zero divisor faults in every signedness, so only a positivity proof
    /// discharges it — loop-invariance does not.
    pub fn needs_zero_guard(self) -> bool {
        matches!(self, DivGuard::Checked | DivGuard::MagicMultiplyInvariant)
    }

    /// Whether the `INT_MIN / -1` overflow guard must still be emitted.
    ///
    /// The fault exists only for a signed division whose divisor is not proven
    /// positive; an unsigned operation cannot reach it at all.
    pub fn needs_overflow_guard(self) -> bool {
        matches!(self, DivGuard::Checked | DivGuard::MagicMultiplyInvariant)
    }

    /// Whether codegen may replace the hardware division with a hoisted
    /// reciprocal and a multiply.
    pub fn uses_magic_multiply(self) -> bool {
        matches!(
            self,
            DivGuard::MagicMultiplyInvariant | DivGuard::MagicMultiplyProvenPositive
        )
    }
}

#[cfg(test)]
mod tests {
    use axle_interval::Interval;

    use super::*;
    use crate::stamp::{PassId, Reason};

    #[test]
    fn test_div_guard_default_keeps_both_guards_and_the_hardware_instruction() {
        // The conservative direction: an un-run analysis must cost a compare and
        // a slow instruction, never a dropped guard on a divisor nothing bounded.
        let g = DivGuard::default();
        assert_eq!(g, DivGuard::Checked);
        assert!(g.needs_zero_guard());
        assert!(g.needs_overflow_guard());
        assert!(!g.uses_magic_multiply());
    }

    #[test]
    fn test_div_guard_loop_invariance_alone_keeps_both_guards() {
        // Invariance proves the divisor does not change, not that it is
        // non-zero: dropping the guards here is the UB this separation prevents.
        let g = DivGuard::MagicMultiplyInvariant;
        assert!(g.needs_zero_guard());
        assert!(g.needs_overflow_guard());
        assert!(g.uses_magic_multiply());
    }

    #[test]
    fn test_div_facts_default_is_the_fully_guarded_plan_with_no_range_claim() {
        let f = DivFacts::default();
        assert_eq!(*f.guard, DivGuard::Checked);
        assert_eq!(*f.lhs_range, ProvenRange::Unknown);
        assert_eq!(*f.rhs_range, ProvenRange::Unknown);
    }

    /// The provenance belongs to whoever established the value: a pass that
    /// reaches the same plan again must not take the credit.
    #[test]
    fn test_set_guard_equal_plan_keeps_the_first_provenance() {
        let mut f = DivFacts::default();
        f.set_guard(Stamped::new(
            DivGuard::ProvenPositiveDivisor,
            PassId::DivGuard,
            Reason::ProvenPositiveDivisorRange,
        ));
        f.set_guard(Stamped::new(
            DivGuard::ProvenPositiveDivisor,
            PassId::LoopInvariantDivisor,
            Reason::DivisorLoopInvariant,
        ));
        assert_eq!(f.guard.by, PassId::DivGuard);
        assert_eq!(f.guard.why, Reason::ProvenPositiveDivisorRange);
    }

    #[test]
    fn test_set_guard_different_plan_takes_the_new_provenance() {
        let mut f = DivFacts::default();
        f.set_guard(Stamped::new(
            DivGuard::ProvenPositiveDivisor,
            PassId::DivGuard,
            Reason::ProvenPositiveDivisorRange,
        ));
        f.set_guard(Stamped::new(
            DivGuard::MagicMultiplyProvenPositive,
            PassId::LoopInvariantDivisor,
            Reason::DivisorLoopInvariant,
        ));
        assert_eq!(*f.guard, DivGuard::MagicMultiplyProvenPositive);
        assert_eq!(f.guard.by, PassId::LoopInvariantDivisor);
    }

    #[test]
    fn test_div_facts_round_trip_drops_the_unpersisted_ranges() {
        // The ranges are deliberately absent from the persisted form: a bound
        // proved against one body's flow does not describe the numbering a
        // monomorphised copy lands in.
        let cfg = bincode::config::standard();
        let f = DivFacts {
            guard: Stamped::new(
                DivGuard::ProvenPositiveDivisor,
                PassId::DivGuard,
                Reason::ProvenPositiveDivisorRange,
            ),
            rhs_range: Stamped::new(
                ProvenRange::Proven(Interval::range(1, 8)),
                PassId::Range,
                Reason::ProvenNonNegativeCount,
            ),
            ..Default::default()
        };
        let bytes = bincode::serde::encode_to_vec(f, cfg).expect("encode");
        let (back, _): (DivFacts, usize) =
            bincode::serde::decode_from_slice(&bytes, cfg).expect("decode");
        assert_eq!(back.guard, f.guard);
        assert_eq!(*back.rhs_range, ProvenRange::Unknown);
    }

    #[test]
    fn test_div_guard_round_trips_through_bincode() {
        let cfg = bincode::config::standard();
        for g in [
            DivGuard::Checked,
            DivGuard::ProvenPositiveDivisor,
            DivGuard::MagicMultiplyInvariant,
            DivGuard::MagicMultiplyProvenPositive,
        ] {
            let bytes = bincode::serde::encode_to_vec(g, cfg).expect("encode");
            let (back, _): (DivGuard, usize) =
                bincode::serde::decode_from_slice(&bytes, cfg).expect("decode");
            assert_eq!(back, g);
        }
    }
}
