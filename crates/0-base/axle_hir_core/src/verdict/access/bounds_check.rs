//! Whether an indexed access keeps its runtime bounds guard, and what a later
//! proof or a withdrawn premise does to that decision.

use crate::stamp::{PassId, Reason, Stamped};

/// Decision for the runtime bounds guard codegen emits before an
/// `arr[i]` GEP. Stamped by `bounds::check_index_access` at lowering
/// (the only point the `BoundsScope` range info is live), read by
/// codegen. Mirrors the sema-decides-codegen-transcribes idiom of
/// [`crate::ArrayCountCheck`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum BoundsCheckPolicy {
    /// Conservative default — codegen emits `icmp uge idx, N → trap`
    /// against a statically-known length `N`. A missed elision only
    /// adds a redundant check, never UB.
    #[default]
    Checked,
    /// **Sema proved** `0 ≤ idx < N` against the live range scope — codegen
    /// emits the bare GEP, no guard.
    ///
    /// Distinct from [`Self::Waived`], and the distinction is the point: both
    /// mean "emit no guard", and they mean opposite things about *why*. A
    /// proof is the compiler's, so an access standing behind it may be reasoned
    /// from — a dominator set may be seeded from it, and `inbounds` may be
    /// claimed on the strength of it. A waiver is the author's, and the
    /// compiler knows nothing. Collapsing the two left codegen's own reason
    /// string ("sema proved the bound") false on every `unsafe` access, and
    /// left the elision passes unable to state which one they were declining.
    Elided,
    /// The **author** signed for the bound under `unsafe` (`getUnchecked` /
    /// `setUnchecked`). Codegen emits no guard, exactly as for [`Self::Elided`],
    /// and nothing else may be inferred: the compiler proved nothing here, so
    /// no dominator set is seeded from it and no claim rests on it.
    Waived,
}

impl BoundsCheckPolicy {
    /// The policy that follows from `proven` being concluded about an access
    /// holding `self`.
    ///
    /// A proof removes a guard the compiler placed ([`Self::Checked`] becomes
    /// [`Self::Elided`]) and does nothing else. It does not reclassify the
    /// author's [`Self::Waived`] as a compiler proof, which would seed a
    /// dominator set from a bound nobody proved, and nothing here puts a
    /// removed guard back. [`Stamped::concluded`] is its one caller.
    #[must_use]
    pub fn after(self, proven: Self) -> Self {
        match (self, proven) {
            (Self::Checked, Self::Elided) => Self::Elided,
            (Self::Checked, Self::Checked)
            | (Self::Checked, Self::Waived)
            | (Self::Elided, Self::Checked)
            | (Self::Elided, Self::Elided)
            | (Self::Elided, Self::Waived)
            | (Self::Waived, Self::Checked)
            | (Self::Waived, Self::Elided)
            | (Self::Waived, Self::Waived) => self,
        }
    }
}

impl Stamped<BoundsCheckPolicy> {
    /// The stamp after `verdict` is concluded about the access holding `self`:
    /// replaced whole, provenance included, when the policy moves
    /// ([`BoundsCheckPolicy::after`]), kept when it does not.
    ///
    /// So the first proof that elides a guard is the one recorded: a second
    /// system proving the same access again changes nothing, and a dump names
    /// the system whose proof the elision rests on. The node doors
    /// (`HirIndexExpr::set_check`, `HirLValue::set_index_check`) are its
    /// callers.
    #[must_use]
    pub fn concluded(self, verdict: Self) -> Self {
        self.merged_with(verdict, Self::first_prover_supersedes)
    }

    /// The merge rule of a bounds verdict: the candidate replaces the held stamp
    /// only when it moves the policy, so the first system that elides a guard
    /// keeps the credit.
    fn first_prover_supersedes(held: &Self, candidate: &Self) -> bool {
        held.value.after(candidate.value) != held.value
    }

    /// The stamp once the premise of the lowering-time length proof is gone:
    /// the guard comes back when the elision is that proof's, and every other
    /// stamp is kept.
    ///
    /// The one way a removed guard is put back, and narrow on purpose. Lowering
    /// proves `xs[i]` under `for (i of 0..xs.length)` on the premise that the
    /// header reads `xs.length` again on every turn, so `i` is below the length
    /// of the `xs` the access reads; only the pass that binds that end once
    /// knows when the premise stops holding. A proof by any other system rests
    /// on its own premises, and an author's waiver on none, so both stay.
    #[must_use]
    pub fn without_symbolic_length_proof(self) -> Self {
        let symbolic_length_proof = Stamped::new(
            BoundsCheckPolicy::Elided,
            PassId::Lowering,
            Reason::SymbolicLengthGuard,
        );
        match self == symbolic_length_proof {
            true => Stamped::conservative(BoundsCheckPolicy::Checked),
            false => self,
        }
    }

    /// An access the compiler built over an index it chose inside a buffer it
    /// chose, under `policy`. It fixes the provenance pair (`Lowering`,
    /// `SynthesisedInBounds`) so no site restates it with a wrong half.
    pub fn synthesised_with(policy: BoundsCheckPolicy) -> Self {
        Self::new(policy, PassId::Lowering, Reason::SynthesisedInBounds)
    }

    /// An access the compiler built over an index it chose inside a buffer it
    /// chose: no guard, concluded where the access is synthesised.
    pub fn synthesised_in_bounds() -> Self {
        Self::synthesised_with(BoundsCheckPolicy::Elided)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_bounds_check_policy_defaults_to_checked() {
        assert_eq!(BoundsCheckPolicy::default(), BoundsCheckPolicy::Checked);
    }

    #[test]
    fn test_bounds_check_policy_witnesses_are_distinct() {
        assert_ne!(BoundsCheckPolicy::Checked, BoundsCheckPolicy::Elided);
    }

    /// A proof by `by` under `why`.
    fn elided_by(by: PassId, why: Reason) -> Stamped<BoundsCheckPolicy> {
        Stamped::new(BoundsCheckPolicy::Elided, by, why)
    }

    #[test]
    fn test_bounds_check_concluded_takes_the_verdict_on_a_compiler_guard() {
        let checked = Stamped::conservative(BoundsCheckPolicy::Checked);
        let verdict = elided_by(PassId::Range, Reason::StaticRangeBelowLength);
        assert_eq!(checked.concluded(verdict), verdict);
    }

    #[test]
    fn test_bounds_check_concluded_keeps_the_first_prover() {
        let first = elided_by(PassId::Range, Reason::StaticRangeBelowLength);
        let second = elided_by(PassId::Relational, Reason::RelationalUpperAndLower);
        assert_eq!(first.concluded(second), first);
    }

    #[test]
    fn test_bounds_check_concluded_leaves_an_authors_waiver_a_waiver() {
        let waived = Stamped::new(
            BoundsCheckPolicy::Waived,
            PassId::Lowering,
            Reason::AuthorWaived,
        );
        let verdict = elided_by(PassId::BoundsDom, Reason::DominatingGuard);
        assert_eq!(waived.concluded(verdict), waived);
    }

    /// Reddens when the withdrawal keeps the lowering-time length proof: the
    /// access would read past an array its loop rebinds.
    #[test]
    fn test_bounds_check_without_symbolic_length_proof_puts_its_guard_back() {
        let proof = elided_by(PassId::Lowering, Reason::SymbolicLengthGuard);
        assert_eq!(
            proof.without_symbolic_length_proof(),
            Stamped::conservative(BoundsCheckPolicy::Checked)
        );
    }

    /// Reddens when the withdrawal reaches past its own proof: a static range,
    /// another system's proof and an author's waiver rest on other premises.
    #[test]
    fn test_bounds_check_without_symbolic_length_proof_keeps_every_other_stamp() {
        let kept = [
            elided_by(PassId::Lowering, Reason::StaticRangeBelowLength),
            elided_by(PassId::Relational, Reason::RelationalUpperAndLower),
            Stamped::new(
                BoundsCheckPolicy::Waived,
                PassId::Lowering,
                Reason::AuthorWaived,
            ),
            Stamped::conservative(BoundsCheckPolicy::Checked),
        ];
        for stamp in kept {
            assert_eq!(stamp.without_symbolic_length_proof(), stamp);
        }
    }

    #[test]
    fn test_bounds_check_never_puts_a_removed_guard_back() {
        let elided = BoundsCheckPolicy::Elided;
        assert_eq!(
            elided.after(BoundsCheckPolicy::Checked),
            BoundsCheckPolicy::Elided
        );
    }
}
