//! `Stamped<T>` — a proven fact, and the record of what proved it.
//!
//! # Pipeline role
//!
//! The founding contract says sema decides and codegen transcribes, which the
//! HIR implements by carrying a *value*: `check = Elided`, `len_source =
//! Const(8)`. That is enough for codegen, and not enough for anyone reading a
//! `--emit=hir` dump, because the interesting question about a stamped fact is
//! never *what* it says. It is **why**.
//!
//! A wrong `Elided` is an unguarded out-of-bounds write. Finding it means
//! answering "which pass decided this, under which rule?" — and with a bare
//! value that question is answered by re-deriving the analysis by hand, which
//! is exactly the work the stamp was supposed to have done once. `Stamped<T>`
//! carries the answer with the value.
//!
//! ```text
//! len_source = Const(8)  [len_source: DeclaringInitConstCount]
//! check      = Elided    [relational: RelationalUpperAndLower]
//! ```
//!
//! # Why the reason is an enum and not a string
//!
//! A `&'static str` would be cheaper to write and worthless to maintain: two
//! passes would spell the same rule differently, a renamed rule would leave
//! stale text behind, and nothing would notice. [`Reason`] is an enum for the
//! same reason every classifier in [`crate::ty`] is a total match — adding a
//! rule is a change to a type, so it surfaces at every site that enumerates
//! reasons rather than silently joining a bucket.
//!
//! # Why the reason is what makes invalidation possible
//!
//! A fact can outlive its proof. Hoisting an indexed read out of a loop carries
//! its elided bounds check along while the guard that justified the elision
//! stays behind — a miscompile nothing reports. The defence is
//! [`invalidate`]: every [`Reason`] belongs to exactly one
//! [`Invalidates`] group, so a transformation declares what it destroys and the
//! facts proved under a destroyed rule fall back to their conservative default.
//!
//! Without the reason, invalidation could only be "discard everything", which
//! is the same as having none, because no pass would pay that price.
//!
//! # Cost
//!
//! Two bytes beside the value (both enums are `u8`-shaped), and `Default` so a
//! `..Default::default()` literal is unchanged (CONV-026). A fact whose
//! provenance is genuinely uninteresting — a value that is simply what the
//! source said — is not obliged to wear this; the wrapper is for *derived*
//! facts, the ones a pass concluded rather than read.

mod invalidation;
mod pass;
mod reason;

pub use invalidation::{invalidate, Invalidates};
pub use pass::PassId;
pub use reason::Reason;

use std::ops::Deref;

use serde::{Deserialize, Serialize};

/// A fact, the pass that proved it, and the rule it proved it under.
///
/// Read through [`value`](Self::value) at a consumer; construct through
/// [`new`](Self::new) at the pass that proves it. The provenance is inert to
/// every consumer — two `Stamped` values compare and hash on all three fields,
/// so a pass that re-stamps the same value under a different rule is a visible
/// change, which is the point.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub struct Stamped<T> {
    /// The fact itself — what a consumer reads.
    pub value: T,
    /// Which pass concluded it.
    pub by: PassId,
    /// Under which rule.
    pub why: Reason,
}

impl<T> Stamped<T> {
    /// A fact with its provenance.
    pub fn new(value: T, by: PassId, why: Reason) -> Self {
        Self { value, by, why }
    }

    /// A value no analysis has revisited — lowering's own, under no rule. The
    /// starting point every fact is refined *from*, and the honest stamp for a
    /// conservative default.
    pub fn conservative(value: T) -> Self {
        Self {
            value,
            by: PassId::Lowering,
            why: Reason::Conservative,
        }
    }

    /// Replace the fact, recording the pass and rule that refined it. Used by a
    /// pass that overwrites an earlier, weaker answer — the provenance moves
    /// with the value, so a dump never shows a new value under an old reason.
    pub fn refine(&mut self, value: T, by: PassId, why: Reason) {
        self.value = value;
        self.by = by;
        self.why = why;
    }

    /// The provenance as it renders in a `--emit=hir` dump: `[pass: reason]`.
    /// Elided entirely for an unrevisited conservative default, which is the
    /// common case and carries no information.
    pub fn provenance(&self) -> Option<String> {
        if self.by == PassId::Lowering && self.why == Reason::Conservative {
            return None;
        }
        Some(format!("[{:?}: {:?}]", self.by, self.why))
    }
}

impl<T: Default> Stamped<T> {
    /// Fall back to the conservative default when `what` destroys the rule this
    /// fact was proved under. Returns whether the fact was reset.
    ///
    /// Two independent ways a fact can be destroyed, and both are checked:
    /// its [`Reason`] belongs to the group `what` names, or `what` renumbers
    /// nodes and the [`PassId`] that stamped it reasons over node identity.
    ///
    /// A value lowering produced under no rule survives every group:
    /// [`Reason::Conservative`] belongs to [`Invalidates::Nothing`] and
    /// [`PassId::Lowering`] survives renumbering, so an unrevisited default is
    /// never churned.
    pub fn invalidated_by(&mut self, what: Invalidates) -> bool {
        if !invalidation::destroys(what, self.by, self.why) {
            return false;
        }
        *self = Stamped::conservative(T::default());
        true
    }
}

impl<T> Deref for Stamped<T> {
    type Target = T;

    /// Read-through to the fact, so a consumer that does not care about
    /// provenance reads `*stamped` or calls the value's methods directly.
    fn deref(&self) -> &T {
        &self.value
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_provenance_is_silent_for_an_unrevisited_default() {
        // The common case. A dump that annotated every conservative default
        // would bury the handful of lines that carry real information.
        let s: Stamped<u32> = Stamped::conservative(0);
        assert_eq!(s.provenance(), None);
    }

    #[test]
    fn test_provenance_names_the_pass_and_the_rule() {
        let s = Stamped::new(1u32, PassId::Relational, Reason::RelationalUpperAndLower);
        assert_eq!(
            s.provenance().as_deref(),
            Some("[Relational: RelationalUpperAndLower]")
        );
    }

    #[test]
    fn test_refine_moves_the_provenance_with_the_value() {
        // The failure this prevents: a new value shown under the reason that
        // produced the old one, which is worse than no provenance at all.
        let mut s = Stamped::conservative(0u32);
        s.refine(8, PassId::LenSource, Reason::DeclaringInitConstCount);
        assert_eq!(s.value, 8);
        assert_eq!(s.by, PassId::LenSource);
        assert_eq!(s.why, Reason::DeclaringInitConstCount);
    }

    #[test]
    fn test_two_stamps_of_one_value_under_different_rules_are_not_equal() {
        // Provenance is part of the fact, not a comment beside it: a pass that
        // re-proves the same value under a different rule is a real change.
        let a = Stamped::new(true, PassId::Range, Reason::StaticRangeBelowLength);
        let b = Stamped::new(true, PassId::Relational, Reason::RelationalUpperAndLower);
        assert_ne!(a, b);
    }

    #[test]
    fn test_deref_reads_through_to_the_fact() {
        let s = Stamped::new(7u32, PassId::Range, Reason::StaticRangeBelowLength);
        assert_eq!(*s, 7);
    }

    #[test]
    fn test_invalidated_by_resets_a_fact_whose_rule_the_group_destroys() {
        let mut s = Stamped::new(true, PassId::BoundsDom, Reason::DominatingGuard);
        assert!(s.invalidated_by(Invalidates::ControlFlow));
        assert_eq!(s, Stamped::conservative(false));
    }

    #[test]
    fn test_invalidated_by_leaves_an_unrelated_fact_alone() {
        // The half that matters: an invalidation that resets more than its group
        // is indistinguishable from discarding everything.
        let s0 = Stamped::new(true, PassId::LenSource, Reason::ReceiverTypeStaticArray);
        let mut s = s0;
        assert!(!s.invalidated_by(Invalidates::ControlFlow));
        assert_eq!(s, s0);
    }

    #[test]
    fn test_invalidated_by_never_touches_an_unrevisited_default() {
        let mut s: Stamped<bool> = Stamped::conservative(false);
        for what in [
            Invalidates::Nothing,
            Invalidates::NodeNumbering,
            Invalidates::ControlFlow,
            Invalidates::BindingIdentity,
            Invalidates::Layout,
        ] {
            assert!(!s.invalidated_by(what));
        }
    }
}
