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
//! stale text behind, and nothing would notice. A variant is also what a
//! consumer can match on, where a string can only be printed — a rule that
//! needs to be *acted on* rather than displayed has to exist as a name.
//!
//! # Cost
//!
//! Two bytes beside the value (both enums are `u8`-shaped), and `Default` so a
//! `..Default::default()` literal is unchanged (CONV-026).
//!
//! # When a fact does *not* wear this
//!
//! The criterion is consumption, not derivation. The wrapper earns its two bytes
//! when something reads the provenance back: a reader of `by` / `why`, or the
//! fingerprint, which hashes the stamp whole so a pass re-proving one value under
//! a different rule reports as a change. A derived fact nothing asks the origin
//! of — [`crate::HirFunction::intrinsic`], whose single variant already names its
//! rule — is a bare value; wrapping it buys a `Deref` and two bytes for a string
//! no one prints.

mod pass;
mod reason;

use std::ops::Deref;

pub use pass::PassId;
pub use reason::Reason;
use serde::{Deserialize, Serialize};

use crate::expr::BoundsCheckPolicy;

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

    /// A value no analysis has revisited — lowering's own, under no rule: the
    /// honest stamp for a conservative default.
    pub fn conservative(value: T) -> Self {
        Self {
            value,
            by: PassId::Lowering,
            why: Reason::Conservative,
        }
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

impl Stamped<BoundsCheckPolicy> {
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
}
