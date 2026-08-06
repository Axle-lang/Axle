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
//! # Cost
//!
//! Two bytes beside the value (both enums are `u8`-shaped), and `Default` so a
//! `..Default::default()` literal is unchanged (CONV-026). A fact whose
//! provenance is genuinely uninteresting — a value that is simply what the
//! source said — is not obliged to wear this; the wrapper is for *derived*
//! facts, the ones a pass concluded rather than read.

use serde::{Deserialize, Serialize};

/// The pass that stamped a fact.
///
/// One variant per *writer*, not per pass in the schedule: a pass that stamps
/// nothing has no place here. Kept in the same vocabulary as
/// `axle_sema::hir_analyses::schedule`'s pass names so a dump line and a
/// schedule entry read as the same thing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum PassId {
    /// Not stamped by an analysis — the value lowering produced, or a default
    /// no pass has revisited. The conservative origin.
    #[default]
    Lowering,
    /// `hir_analyses::range` — the per-value interval interpreter.
    Range,
    /// `hir_analyses::relational` — the difference-bound engine and its tiers.
    Relational,
    /// `hir_analyses::len_source` — the length-source completion.
    LenSource,
    /// `hir_analyses::buf_count` — the stale-count repair.
    BufCount,
    /// `hir_analyses::index_signedness` — index non-negativity and signedness.
    IndexSignedness,
    /// `hir_analyses::bounds_dom` — the dominating-guard walk.
    BoundsDom,
    /// `hir_analyses::bounds_redundancy` — the redundant-guard elimination.
    BoundsRedundancy,
    /// `hir_analyses::loop_bounds_hoist` — the preheader precheck.
    LoopBoundsHoist,
    /// `hir_analyses::loop_shape` — trip count, alignment, independence.
    LoopShape,
    /// `hir_analyses::alloc_routing` — the allocation tier decision.
    AllocRouting,
    /// A codegen-internal contract rather than a proof: an intrinsic whose
    /// signature is unchecked by construction. Named so a dump distinguishes
    /// "proven safe" from "unchecked by contract", which are very different
    /// things to read on an elided check.
    IntrinsicContract,
}

/// The rule that produced a fact.
///
/// Grouped by fact family. A family gains variants as its analysis gains rules;
/// the enum stays flat so a dump line is one token and a reader never has to
/// know which family a reason belongs to in order to read it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum Reason {
    /// Nothing was proven; the value is the safe default. The only reason that
    /// is never interesting, and the reason most facts carry.
    #[default]
    Conservative,

    // ── bounds: why a check was elided ────────────────────────────────────
    /// The index range and the length are both literal, and the range fits.
    StaticRangeBelowLength,
    /// A `for (i of 0..arr.length)` or an `i < arr.length` guard, plus a proven
    /// non-negative index.
    SymbolicLengthGuard,
    /// The relational engine discharged both halves of `0 <= i < bound` —
    /// the upper from a difference relation, the lower from a κ0 edge.
    RelationalUpperAndLower,
    /// The bound arrived as an entry fact every call site guarantees.
    CallerEntryFact,
    /// A loop invariant assumed at the header and verified on the back edge.
    LoopInvariantVerified,
    /// A class invariant (`keys.length == cap`, `mask == cap - 1`) consumed by
    /// a field-rooted access inside the class's own methods.
    ClassInvariant,
    /// A guard dominating this access already proved the same obligation.
    DominatingGuard,
    /// A preheader precheck replaced the per-iteration guard.
    HoistedPrecheck,
    /// Unchecked by the intrinsic's contract, not by proof — a multi-lane
    /// vector access, where a single-element bounds check is the wrong
    /// question. Distinguished from every reason above precisely because it
    /// proves nothing.
    IntrinsicUnchecked,

    // ── length source: where an element count came from ───────────────────
    /// The receiver type still said `T[N]` at lowering.
    ReceiverTypeStaticArray,
    /// The receiver type said `T[]` — the count lives in the header.
    ReceiverTypeDynamicArray,
    /// The declaring initialiser had a constant count and the binding is
    /// single-assignment.
    DeclaringInitConstCount,
    /// The binding is re-bound, so the declaring count describes a buffer it no
    /// longer holds; only the header describes the one being indexed.
    ReboundBufferHeader,
}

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

impl<T> std::ops::Deref for Stamped<T> {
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
}
