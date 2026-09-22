//! The stamped payload a range loop is lowered from, and the two readings of
//! its signedness stamp.
//!
//! Entry: a `HirForOfStmt` sema has already decided every shape question on.
//! Exit: nothing derived — every field here is copied off the HIR, and the two
//! functions below only translate one stamp into the vocabulary the header
//! compare and the induction step are built in.

use axle_common::VectorizeHint;
use axle_hir::{
    HirBlock, HirBoundsPrecheck, HirExpr, HirForPattern, HirTripCount, HirType, RangeSignedness,
};

use axle_codegen_kernel::compare::Signedness;

use super::latch::InductionNuw;

/// Everything [`super::for_of_range`] needs, every field read off the
/// sema-stamped `HirForOfStmt` — this engine derives none of them.
///
/// The two `bool`s travel together through the lowering and would be
/// indistinguishable as adjacent positional arguments, so they are
/// named here rather than at each call (CONV-014/015).
#[derive(Clone, Copy)]
pub(in crate::hir_codegen) struct RangeLoopPlan<'h> {
    /// Induction binding — `for i of lo..hi`.
    pub(in crate::hir_codegen) pattern: &'h HirForPattern,
    /// The `Range` expression the pattern iterates.
    pub(in crate::hir_codegen) iterable: &'h HirExpr,
    /// Element type of the range; sema guarantees an integer here.
    pub(in crate::hir_codegen) elem_ty: &'h HirType,
    /// Loop body.
    pub(in crate::hir_codegen) body: &'h HirBlock,
    /// `@vectorize` / `@unroll` decision, already folded by sema.
    pub(in crate::hir_codegen) vectorize_hint: Option<VectorizeHint>,
    /// `HirForOfStmt::has_outer_continue` — picks the dedicated
    /// `update_bb` shape over folding the increment into the body tail.
    pub(in crate::hir_codegen) body_has_outer_continue: bool,
    /// `HirLoopMeta::arena_per_iteration` — wrap each iteration between
    /// `axle_arena_mark` and `axle_arena_reset_to_mark`, bounding peak
    /// arena footprint by one iteration instead of the whole loop.
    pub(in crate::hir_codegen) arena_per_iteration: bool,
    /// `HirLoopMeta::arena_finalizers_per_iteration` — implied by the flag
    /// above, and carried apart from it because the pair of calls it emits
    /// lands in the hot loop.
    pub(in crate::hir_codegen) arena_finalizers_per_iteration: bool,
    /// `HirForOfStmt::bounds_prechecks` — arrays whose `.length` is
    /// asserted `>= hi` once in the preheader so their `arr[i]` guards are
    /// elided in the body (`hir_analyses::loop_bounds_hoist`).
    pub(in crate::hir_codegen) bounds_prechecks: &'h [HirBoundsPrecheck],
    /// `HirLoopMeta::trip_count` — the bound sema proved on this loop's
    /// iteration count, which the header's back-edge `!prof` weight is a
    /// function of (`hir_analyses::trip_count`). The literal bounds are
    /// right here in `iterable`, and codegen still does not read them:
    /// deriving the count at this site is exactly the drift CONV-001
    /// forbids.
    pub(in crate::hir_codegen) trip_count: HirTripCount,
}

// Sema's `RangeSignedness` stamp decides two things, the header's comparison
// predicate and whether the induction step may carry `nuw`, and they are one
// question: a range that can start negative steps through `-1 → 0`, where a
// `nuw` add poisons the φ and the header then branches on that poison (UB).

/// The header compare's reading: unsigned only when both bounds are proven
/// non-negative.
pub(super) fn compare_signedness(stamp: RangeSignedness) -> Signedness {
    match stamp {
        RangeSignedness::BothNonNeg => Signedness::Unsigned,
        RangeSignedness::MixedSigned => Signedness::Signed,
    }
}

/// Whether the induction step may carry `nuw` — the same stamp, the same
/// answer as [`compare_signedness`].
pub(super) fn induction_nuw(stamp: RangeSignedness) -> InductionNuw {
    match stamp {
        RangeSignedness::BothNonNeg => InductionNuw::Allowed,
        RangeSignedness::MixedSigned => InductionNuw::Forbidden,
    }
}
