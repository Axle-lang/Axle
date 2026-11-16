//! The stamped payload a range loop is lowered from.
//!
//! Entry: a `HirForOfStmt` sema has already decided every shape question on.
//! Exit: nothing derived — every field here is copied off the HIR.

use axle_common::VectorizeHint;
use axle_hir::{
    HirBlock, HirBoundsPrecheck, HirExpr, HirForPattern, HirTripCount, HirType, InclusiveStep,
};

/// Everything [`super::for_of_range`] needs, every field read off the
/// sema-stamped `HirForOfStmt`; this engine derives none of them.
///
/// The three flags are named fields because adjacent positional arguments could
/// not be told apart at a call.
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
    /// `HirForOfStmt::has_outer_continue`: picks the dedicated `update_bb` shape
    /// over folding the increment into the body tail.
    pub(in crate::hir_codegen) body_has_outer_continue: bool,
    /// `HirLoopMeta::arena_per_iteration`: wraps each iteration between
    /// `axle_arena_mark` and `axle_arena_reset_to_mark`, bounding the peak arena
    /// footprint by one iteration instead of the whole loop.
    pub(in crate::hir_codegen) arena_per_iteration: bool,
    /// `HirLoopMeta::arena_finalizers_per_iteration`: implied by the flag above,
    /// carried apart from it because its pair of calls lands in the hot loop.
    pub(in crate::hir_codegen) arena_finalizers_per_iteration: bool,
    /// `HirForOfStmt::bounds_prechecks`: arrays whose `.length` is asserted
    /// `>= hi` once in the preheader so their `arr[i]` guards are elided in the
    /// body (`hir_analyses::loop_bounds_hoist`).
    pub(in crate::hir_codegen) bounds_prechecks: &'h [HirBoundsPrecheck],
    /// `HirLoopMeta::trip_count`: the bound sema proved on the iteration count
    /// (`hir_analyses::trip_count`), which decides the header's back-edge `!prof`
    /// weight. The literal bounds sit in `iterable`, yet the count is not derived
    /// from them here.
    pub(in crate::hir_codegen) trip_count: HirTripCount,
    /// `HirLoopMeta::inclusive_step`: whether an inclusive range's last step
    /// stays inside the counter type, which decides an unconditional latch
    /// over the wrap-guarded one.
    pub(in crate::hir_codegen) inclusive_step: InclusiveStep,
}
