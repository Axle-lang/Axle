//! Why an answer is what it is — the justification an engine computes beside
//! its number, instead of the caller reconstructing one.
//!
//! Pure, language-agnostic mechanism (L0, R-09): every payload is an opaque
//! `u32` key, a hop count, or a caller-assigned [`SourceTag`]. The kernel never
//! learns what a key or a source *means*; it reports only which of its own
//! stores decided and — when none did — which of the three distinct failures
//! happened.
//!
//! # Why the failures are told apart
//!
//! A caller holding only `false` has one move: keep the check. A caller holding
//! the reason has three. [`Why::HopBudgetExhausted`] says the answer may change
//! under a larger budget, so re-asking *this* obligation is worth the compile
//! time; [`Why::Unbounded`] says no budget helps and the missing fact has to
//! come from somewhere else; [`Why::RefusedVacuous`] says the store contradicts
//! itself, which is never a precision problem and usually a defect in whatever
//! filled it.
//!
//! Collapsed into one `false` — or, as the numeric answers are, into
//! one `POS_INF` — those three are indistinguishable, and the two opposite
//! reactions they call for become guesswork.
//!
//! # Entry / exit invariants
//!
//! A [`Why`] borrows nothing and allocates nothing, so it outlives the query
//! that produced it and crosses a phase boundary unchanged.
//!
//! It is a **report, never a licence**: a caller acts on the value and reads
//! the justification only to explain, to retry, or to diagnose — a `Why` that
//! looks conclusive still says nothing the value did not already say.

/// An opaque provenance label: which source proved a fact.
///
/// The kernel assigns none and interprets none — it transports the `u16` a
/// caller stamped on its own deposit, so a diagnostic can name the analysis
/// that carried a bound without this crate knowing analyses exist.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub struct SourceTag(pub u16);

/// The justification behind one answer.
///
/// The proving variants name *which store* decided, because the two are fed by
/// different callers and a missing fact is fixed where it was supposed to come
/// from.
///
/// The refusing variants name *why nothing decided*, which is the part a
/// bare `false` destroys.
#[must_use]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Why {
    /// The per-term interval store carried it, on this key.
    ///
    /// `source` is the deposit that last tightened that key, when the answer
    /// came through a [`crate::bounds::FactStore`] that tracks provenance, and
    /// `None` for a key no deposit ever moved (a store-wide default, or a bare
    /// [`crate::bounds::Intervals`] with no provenance to report).
    Interval {
        /// The term the bound was read off.
        key: u32,
        /// The deposit that last tightened it.
        source: Option<SourceTag>,
    },
    /// The difference store carried it, composing constraints transitively
    /// within the budget the query was given.
    Relational {
        /// The hop budget the answer was found under.
        hops: u32,
    },
    /// Both stores answer, so neither is the reason on its own — or the answer
    /// is one store's bound composed with the other's, which no single store
    /// concludes.
    Composed,
    /// Not proven: no store bounds the pair, and no larger budget would change
    /// that — the relaxation converged with the target still unreached.
    Unbounded {
        /// The minuend of the difference that was asked for.
        hi: u32,
        /// The subtrahend.
        lo: u32,
    },
    /// Not proven: the transitive walk stopped because its budget ran out, not
    /// because it converged. A larger budget may reach the target.
    HopBudgetExhausted {
        /// The minuend of the difference that was asked for.
        hi: u32,
        /// The subtrahend.
        lo: u32,
        /// The budget that ran out.
        budget: u32,
    },
    /// Not proven: a store on this key is contradictory (⊥), and the vacuous
    /// discharge it would license is refused — see [`crate::bounds::Stores`].
    RefusedVacuous {
        /// The term whose facts contradict each other.
        key: u32,
    },
}

/// A value carrying the justification that produced it.
///
/// The value is what a caller acts on; the [`Why`] is what it reports. Keeping
/// them in one type is what stops the justification from being *chosen* at the
/// consumer — the alternative every hand-written "reason" field becomes.
#[must_use]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Proven<T> {
    /// The answer.
    pub value: T,
    /// How it was reached.
    pub why: Why,
}

impl<T> Proven<T> {
    /// Pair an answer with its justification.
    pub fn new(value: T, why: Why) -> Self {
        Proven { value, why }
    }

    /// The answer.
    pub fn value(&self) -> &T {
        &self.value
    }

    /// How it was reached.
    pub fn why(&self) -> Why {
        self.why
    }

    /// Combine two justified answers with `f`.
    ///
    /// The result keeps the shared justification when both agree and reports
    /// [`Why::Composed`] otherwise, because `f` is opaque here: this cannot
    /// tell a conjunction (where the *refusing* side is the reason) from a
    /// minimum (where the *deciding* side is).
    ///
    /// A caller that needs one side singled out keeps the two [`Proven`]s apart
    /// rather than composing them.
    pub fn compose<U, V>(self, other: Proven<U>, f: impl FnOnce(T, U) -> V) -> Proven<V> {
        let why = if self.why == other.why {
            self.why
        } else {
            Why::Composed
        };
        Proven::new(f(self.value, other.value), why)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_compose_keeps_a_shared_justification() {
        let a = Proven::new(2i32, Why::Composed);
        let b = Proven::new(3i32, Why::Composed);
        let c = a.compose(b, |x, y| x + y);
        assert_eq!(c.value, 5);
        assert_eq!(c.why(), Why::Composed);
    }

    #[test]
    fn test_compose_of_two_different_justifications_is_composed() {
        let a = Proven::new(1i32, Why::Relational { hops: 4 });
        let b = Proven::new(
            1i32,
            Why::Interval {
                key: 7,
                source: Some(SourceTag(1)),
            },
        );
        assert_eq!(a.compose(b, |x, y| x + y).why(), Why::Composed);
    }

    #[test]
    fn test_compose_of_a_proof_and_a_refusal_does_not_keep_the_refusal() {
        // The documented limitation, pinned rather than left to be discovered:
        // `compose` cannot see which side `f` made load-bearing, so a caller
        // that needs the refusing side named must not route it through here.
        let proof = Proven::new(true, Why::Relational { hops: 2 });
        let refusal = Proven::new(false, Why::RefusedVacuous { key: 1 });
        let both = proof.compose(refusal, |x, y| x && y);
        assert!(!both.value);
        assert_eq!(both.why(), Why::Composed);
    }

    #[test]
    fn test_value_reads_the_answer_back() {
        let p = Proven::new(9u32, Why::Unbounded { hi: 0, lo: 1 });
        assert_eq!(*p.value(), 9);
    }

    #[test]
    fn test_compose_of_relational_proofs_at_different_depths_is_composed() {
        const HOPS_DEEP: u32 = 4;
        const HOPS_SHALLOW: u32 = 2;
        let deep = Proven::new(true, Why::Relational { hops: HOPS_DEEP });
        let shallow = Proven::new(true, Why::Relational { hops: HOPS_SHALLOW });
        assert_eq!(
            deep.compose(shallow, |x, y| x && y).why(),
            Why::Composed,
            "the hop count is part of the justification, so two counts disagree"
        );
    }

    #[test]
    fn test_compose_applies_the_receiver_as_the_first_argument() {
        let left = Proven::new(10i32, Why::Composed);
        let right = Proven::new(3i32, Why::Composed);
        assert_eq!(left.compose(right, |x, y| x - y).value, 7);
    }

    #[test]
    fn test_compose_keeps_a_budget_exhaustion_both_sides_share() {
        const HI: u32 = 1;
        const LO: u32 = 2;
        const BUDGET: u32 = 8;
        let exhausted = Why::HopBudgetExhausted {
            hi: HI,
            lo: LO,
            budget: BUDGET,
        };
        let a = Proven::new(false, exhausted);
        let b = Proven::new(false, exhausted);
        assert_eq!(a.compose(b, |x, y| x || y).why(), exhausted);
    }

    #[test]
    fn test_compose_of_budget_exhaustions_with_different_budgets_is_composed() {
        const HI: u32 = 1;
        const LO: u32 = 2;
        const BUDGET_USED: u32 = 8;
        const BUDGET_OTHER: u32 = 16;
        let a = Proven::new(
            false,
            Why::HopBudgetExhausted {
                hi: HI,
                lo: LO,
                budget: BUDGET_USED,
            },
        );
        let b = Proven::new(
            false,
            Why::HopBudgetExhausted {
                hi: HI,
                lo: LO,
                budget: BUDGET_OTHER,
            },
        );
        assert_eq!(a.compose(b, |x, y| x || y).why(), Why::Composed);
    }
}
