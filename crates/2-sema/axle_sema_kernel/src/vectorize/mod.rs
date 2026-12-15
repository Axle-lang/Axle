//! The vectorisation engine — whether a counted loop becomes lanes, and how.
//!
//! Pure, language-agnostic mechanism (L0, R-09). A caller states its loop in
//! [`description`]'s vocabulary — same-index accesses at a constant offset,
//! loop-invariant values, lane-wise operations, `let` temporaries, selects,
//! stores and reductions — and the engine answers with a [`Verdict`]: a [`Plan`]
//! naming every choice, or a [`Refusal`] naming the one reason. The engine is
//! total: any description gets an answer, a refusal changes nothing, and the
//! verdict is `#[must_use]`.
//!
//! ```text
//!   caller's loop ──► description::Loop ──► plan() ──► Verdict ──► caller's loop
//!        (one translation in)        check ─► decide     (one translation out)
//! ```
//!
//! - [`description`] — the vocabulary the caller speaks.
//! - [`operators`] — the lane-wise operators a node computes with.
//! - [`access`] — how an access moves with the induction: one element per
//!   iteration, or one member of an interleaved record.
//! - [`floor`] — whether the evidence about a trip count says "too short".
//! - [`lane`] — the width and class of one lane.
//! - `check` — every reason a loop stays scalar. `statements` holds the
//!   statement half, including the dependence rule; `loads` (what a statement
//!   reads) and `interleave` (the rule for a record read at a stride) are its
//!   two parts.
//! - `mask` — which nodes hold a mask, and where a mask may be read.
//! - `exact` — what the plan may claim about the addition forming a lane index.
//! - [`plan`] — lane count, remainder strategy, accumulators, fusion, guards.
//! - [`refusal`] — one variant per reason.
//!
//! The engine reads the index algebra of [`crate::induction`]: an access is a
//! [`crate::induction::Recurrence`] over the induction, so "one lane per
//! iteration, a literal away" is a property of the algebra, not of a spelling.

pub mod access;
mod check;
pub mod description;
mod exact;
pub mod floor;
mod interleave;
pub mod lane;
mod loads;
mod mask;
pub mod operators;
pub mod plan;
pub mod refusal;
mod statements;

pub use access::{Access, AccessShape, MAX_INTERLEAVE_STRIDE};
pub use description::{
    AccumulatorId, Bounds, BufferId, Counter, DistinctPair, Expr, ExprId, GuardOwed, IndexKey,
    Loop, Node, ReduceOp, Residual, Start, Stmt, TempId, Trip, Unsupported, INDUCTION_LEVEL,
};
pub use floor::TripEvidence;
pub use lane::{Lane, LaneClass};
pub use operators::{BinaryOp, CompareOp, MaskOp, TrapRisk, UnaryOp};
pub use plan::{
    Cleanup, Contraction, ExactIndex, FusedMultiplyAdd, Guards, IndexWrap, OverlapEntry,
    OwedAccess, Plan, Reassociation, Tail, Target, Verdict,
};
pub use refusal::Refusal;

/// Decide whether `loop_` vectorises on `target`, and how.
///
/// Total: a description that names a missing node, reads a temporary before its
/// definition or holds an [`Expr::Opaque`] is a [`Verdict::Refuse`], never a
/// panic.
pub fn plan(loop_: &Loop, target: &Target) -> Verdict {
    let facts = match check::check(loop_, target) {
        Ok(facts) => facts,
        Err(refusal) => return Verdict::Refuse(refusal),
    };

    match plan::decide(loop_, target, facts) {
        Ok(plan) => Verdict::Vectorise(plan),
        Err(refusal) => Verdict::Refuse(refusal),
    }
}

#[cfg(test)]
mod mask_tests;
#[cfg(test)]
mod tests;
