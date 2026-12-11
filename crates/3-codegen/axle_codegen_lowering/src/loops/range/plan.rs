//! The stamped payload a range loop is lowered from.
//!
//! Entry: a `HirForOfStmt` sema has already decided every shape question on.
//! Exit: nothing derived — every field here is copied off the HIR.

use axle_common::VectorizeHint;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::HirTripCount;

use axle_hir::expr::HirExpr;
use axle_hir::stmt::{HirBlock, HirBoundsPrecheck, HirForPattern, InclusiveStep};

use crate::loops::emit::IterationScope;

/// Everything [`super::for_of_range`] needs, every field read off the
/// sema-stamped `HirForOfStmt`; this engine derives none of them.
///
#[derive(Clone, Copy)]
pub(in crate::loops) struct RangeLoopPlan<'h> {
    /// Induction binding — `for i of lo..hi`.
    pub(in crate::loops) pattern: &'h HirForPattern,
    /// The `Range` expression the pattern iterates.
    pub(in crate::loops) iterable: &'h HirExpr,
    /// Element type of the range; sema guarantees an integer here.
    pub(in crate::loops) elem_ty: &'h HirType,
    /// Loop body.
    pub(in crate::loops) body: &'h HirBlock,
    /// `@vectorize` / `@unroll` decision, already folded by sema.
    pub(in crate::loops) vectorize_hint: Option<VectorizeHint>,
    /// `HirForOfStmt::has_outer_continue`: picks the dedicated `update_bb` shape
    /// over folding the increment into the body tail.
    pub(in crate::loops) body_has_outer_continue: bool,
    /// The arena scope each iteration runs under, which bounds the peak arena
    /// footprint by one iteration instead of the whole loop. Sema's
    /// `loop_arena_scope` stamps it only once it has proved no arena value
    /// outlives the iteration.
    pub(in crate::loops) scope: IterationScope,
    /// `HirForOfStmt::bounds_prechecks`: arrays whose `.length` is asserted
    /// `>= hi` once in the preheader so their `arr[i]` guards are elided in the
    /// body (`hir_analyses::loop_bounds_hoist`).
    pub(in crate::loops) bounds_prechecks: &'h [HirBoundsPrecheck],
    /// `HirLoopMeta::trip_count`: the bound sema proved on the iteration count
    /// (`hir_analyses::trip_count`), which decides the header's back-edge `!prof`
    /// weight. The literal bounds sit in `iterable`, yet the count is not derived
    /// from them here.
    pub(in crate::loops) trip_count: HirTripCount,
    /// `HirLoopMeta::inclusive_step`: whether an inclusive range's last step
    /// stays inside the counter type, which decides an unconditional latch
    /// over the wrap-guarded one.
    pub(in crate::loops) inclusive_step: InclusiveStep,
}
