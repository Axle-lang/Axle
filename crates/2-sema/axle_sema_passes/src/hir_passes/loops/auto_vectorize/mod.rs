//! Auto-vectorisation of affine element-wise loops.
//!
//! Entry: `run`, the whole program, in the post-check schedule after
//! `monotonic_break`. Exit: a recognised loop rewritten into a vectorised main
//! loop plus a scalar residual — its shape decided in `legality` / `bounds` and
//! its HIR construction in `emit` / `reduce`.
//!
//! Pipeline placement: `run_post_check`, after `monotonic_break` and before
//! `slot_class` — `slot_class` then observes the vector loop's fresh induction
//! assignments and keeps that local `Alloca`.
//!
//! Two shapes are recognised, and they are mutually exclusive — the store form
//! targets `HirLValue::Index`, the reduction targets `HirLValue::Local` — so the
//! store form is tried first (`analyze`) and the reduction only when it declines
//! (`analyze_reduction`):
//!
//! - **element-wise store**, `for i of lo..hi { d[i] = <expr over s_k[i]> }`,
//!   whose RHS `build_vec` rebuilds from same-index loads, `splat`s and
//!   `+ - * /` over them. The destination is addressed through a pointer — a
//!   dynamic `T[]`, or an owned / borrowed pointer; a fixed `T[N]` is the
//!   storage itself and stays scalar;
//! - **accumulator reduction**, `for i of lo..hi { acc = acc + <expr over
//!   s_k[i]> }` ([`super::reduce`]) — an integer accumulator vectorises
//!   unconditionally, a float one only under [`axle_hir_core::verdict::FpMode::Fast`], since
//!   splitting the sum into per-lane partials reassociates it. Any operator
//!   other than `+` stays scalar.
//!
//! Sound without an alias analysis: the same-index restriction means each lane
//! reads and writes only its own column, so the lanes stay independent even when
//! `d` aliases a source.
//!
//! The lane count is the widest register the trip count actually fills
//! ([`super::legality`]'s `select_lanes`) — from the host's widest down to
//! `SIMD_BASELINE_LANE_BITS`, halving when a constant trip count cannot fill the
//! widest shape. A trip count, or a ceiling on one, below `AUTOVEC_MIN_TRIP_COUNT`,
//! or one no width ≥ 2 fills (`LaneSpan::is_profitable`), stays scalar. The ceiling
//! comes from a loop bound that is a read of a bounded slot the function never
//! writes (`BoundedSlots`, read once per function); a trip count with no known
//! bound is always profitable, the tail absorbing the remainder.
//!
//! ## Bounds
//!
//! The vector `Load` / `Store` builtins are `BoundsCheckPolicy::Elided` by
//! contract, so a scalar access that *was* guarded cannot simply become one —
//! the trap it would have raised turns into a read or a write past the buffer,
//! with no `unsafe` anywhere. Every buffer the loop indexes — the destination
//! store and each source load the rebuild reports in `VecBuild::buffers` — is
//! therefore asked what its scalar access was stamped, and
//! [`super::bounds`]'s `owed_prechecks` answers either "nothing owed" or a
//! `HirBoundsPrecheck` the vector main loop carries once, after its induction is
//! seeded. A precheck bounds the span from above only, so it is admissible only
//! when `lo` is a non-negative literal; anything else leaves the loop scalar.
//!
//! The residual is emitted with `bounds_prechecks: Vec::new()`, so every access
//! in the cloned body keeps its own guard; `tail_is_statically_empty` drops a
//! residual that provably runs zero times.
//!
//! ## Facts and IDs
//!
//! The rewrite clones the loop it replaces and reuses its bound and body across
//! the main range, the tail range, the aligned trip count and both loops, so
//! every such reuse would carry one `HirNodeId` on several nodes: the finished
//! statement is re-stamped once, at its single installation point
//! (`axle_hir::build::refresh_stmt_ids`).
//!
//! `counts` is `BufferCounts::trusted` over the *pre-rewrite* body — the raw field
//! keeps a re-bound local's first count, so it cannot stand in for it here.
//! `next_local_id` is seeded by `hir_passes::mint_seed` because a `for-of` induction is bound to a phi with no backing `HirLocal`,
//! and published back onto the function when the walk ends.
//!
//! Descent is `walk_hir_block_mut`, bottom-up, so a new statement kind cannot
//! hide a loop from the pass; every candidate's verdict is recorded once through
//! `axle_sema_decisions::record` under `Subject::Vectorisation`.

mod bounds;
mod emit;
mod legality;
mod node;
mod reduce;
mod refusal;
mod walk;

use std::collections::HashMap;

use axle_common::SimdCapabilities;
use axle_diagnostics::Span;
use axle_hir_core::ids::{FunctionId, LocalId};
use axle_hir_core::ty::HirType;
use axle_hir_core::vector::{VectorElem, VectorShape};

use axle_sema_decisions::Blocker;

use axle_hir::expr::{HirExpr, HirExprKind, HirLValue};
use axle_hir::program::{HirLocal, HirProgram, NodeIdAllocator};
use axle_hir::stmt::{HirBlock, HirForOfStmt, HirForPattern, HirStmt, HirStmtKind};
use axle_hir::visitor::HirVisitMut;

use axle_sema_facts::int::bounded_slots::BoundedSlots;
use axle_sema_facts::place::counts::BufferCounts;
use axle_sema_kernel::pass::Changed;

use crate::hir_passes;
use bounds::{owed_prechecks, IndexedBuffer, LaneSpan, OwedPrecheck};
use legality::{is_pure_bound, select_lanes, LaneTarget};
use refusal::{
    BODY_NOT_SINGLE_INDEX_STORE, BOUND_NOT_PURE, DESTINATION_ELEMENT_UNREADABLE,
    DESTINATION_IS_FIXED_ARRAY, DESTINATION_NOT_INDEXED, DESTINATION_NOT_INDEXED_BY_INDUCTION,
    LOCAL_ID_SPACE_EXHAUSTED, NOT_A_FOR_OF_RANGE, NOT_A_RANGE, NO_LANE_WIDTH_FILLS_TRIP_COUNT,
    NO_VECTOR_LANE_FOR_ELEMENT, PATTERN_DESTRUCTURES_ITERATION, PRECHECK_BOUNDS_ABOVE_ONLY,
    RHS_NOT_A_SAME_INDEX_REBUILD,
};

/// Rewrite every vectorisable element-wise loop in the program, choosing
/// the lane count from what `caps` says the target executes natively.
///
/// [`Changed::Yes`] only when at least one loop was replaced: a program with no
/// vectorisable loop is left exactly as it was.
pub(in crate::hir_passes) fn run(program: &mut HirProgram, caps: SimdCapabilities) -> Changed {
    let mut ids = program.take_node_id_allocator();
    let mut changed = Changed::No;
    // Per-function so the main loop can register a fresh induction local in
    // `f.locals` (the `for-of` induction is no writable slot, so it cannot
    // serve as a C-style counter). `f.locals` and `f.body` are disjoint, so
    // both borrow.
    for f in &mut program.functions {
        let next_local = hir_passes::mint_seed(f);
        let fp_mode = f.fp_mode;
        // Read off the *pre-rewrite* body: the counts a binding may be trusted
        // with are a question about the source function, and the rewrite adds
        // only locals of its own.
        let counts = BufferCounts::of(&f.body, &f.locals).trusted();
        let slots = BoundedSlots::of(f);
        let mut v = Vectorizer {
            ids: &mut ids,
            locals: &mut f.locals,
            function: f.id,
            counts,
            slots,
            next_local,
            caps,
            fp_mode,
            rewrote: Changed::No,
        };
        v.visit_block(&mut f.body);
        let next_local = v.next_local;
        changed = changed.or(v.rewrote);
        f.raise_next_local_id(next_local);
    }
    program.restore_node_id_allocator(ids);
    changed
}

/// Why one attempt on a loop left it scalar, with the term that said so.
///
/// The blocker is the premise a reader can supply; the detail is what at *this*
/// loop was missing it. The two travel together because the journal prints them
/// on one line and the record site never saw the loop's shape.
#[derive(Debug, Clone, Copy)]
struct Refusal {
    blocker: Blocker,
    detail: &'static str,
}

/// A refusal that says only "not the form this rewrite recognises".
fn shape_refusal(detail: &'static str) -> Refusal {
    Refusal {
        blocker: Blocker::LoopShapeNotVectorisable,
        detail,
    }
}

/// No fresh `LocalId` could be minted. Named apart from a shape refusal so the
/// journal does not send a reader after a loop shape that was never the problem.
fn exhausted() -> Refusal {
    Refusal {
        blocker: Blocker::LocalIdSpaceExhausted,
        detail: LOCAL_ID_SPACE_EXHAUSTED,
    }
}

struct Vectorizer<'a> {
    ids: &'a mut NodeIdAllocator,
    locals: &'a mut Vec<HirLocal>,
    /// The function being walked — the site every record this pass files names.
    function: FunctionId,
    /// The `static_buf_count`s this pass may read as a length — the map
    /// [`BufferCounts::trusted`] builds over the bindings the body never re-binds.
    /// Read once at entry: the raw field also carries a re-bound local's
    /// count, which the map withholds.
    counts: HashMap<LocalId, u64>,
    /// The declared windows of the function's never-written bounded slots, read
    /// once at entry like [`Self::counts`]: a loop bound that is one of them has
    /// a trip ceiling the lane choice may read, wherever `licm` left the loop.
    slots: BoundedSlots,
    /// Next free `LocalId.0` for this function, seeded past the ids that
    /// carry no `HirLocal` (the `for-of` inductions). Published back onto
    /// `HirFunction::next_local_id` when the walk ends.
    next_local: u32,
    /// Widest lane the target executes. A baseline host keeps the 128-bit
    /// shapes; AVX2 / AVX-512F hosts get 256 / 512-bit ones.
    caps: SimdCapabilities,
    /// Floating-point contract of the function being rewritten. `Contract`
    /// (the default) permits fusing a multiply-add into one `fma`.
    fp_mode: axle_hir_core::verdict::FpMode,
    /// [`Changed::Yes`] once a loop of this function has been replaced.
    rewrote: Changed,
}

/// Shared context for [`Vectorizer::build_vec`] — bundles the two
/// inductions (the original `for-of` `induction`, matched in the body's
/// same-index loads, and the vector main loop's own `iv`, substituted
/// into the emitted `VectorLoad`s) plus the lane shape / element type,
/// so the recursive builder isn't a 6-positional call.
struct VecCtx {
    induction: LocalId,
    iv: LocalId,
    iv_ty: HirType,
    elem_ty: HirType,
    shape: VectorShape,
}

/// What the vector rebuild produced, together with every buffer the same
/// walk read through `buf[i]`.
///
/// The buffers fall out of the walk that *builds* the vector value, so a
/// shape [`Vectorizer::build_vec`] admits cannot escape the bounds rule:
/// there is no second traversal to keep in step with this one. Every
/// `VectorOp::Load` the rebuild emits is `BoundsCheckPolicy::Elided` by
/// contract, so each source whose scalar load was guarded reaches
/// [`bounds::owed_prechecks`].
struct VecBuild<'e> {
    /// The rebuilt `Vec<elem, lanes>` value.
    expr: HirExpr,
    /// Every buffer read while building [`Self::expr`].
    buffers: Vec<IndexedBuffer<'e>>,
}

impl VecBuild<'_> {
    /// A rebuilt leaf that reads no buffer (a splat, a literal).
    fn leaf(expr: HirExpr) -> Self {
        Self {
            expr,
            buffers: Vec::new(),
        }
    }
}

/// One vectorisable loop, fully classified: the induction, its bounds,
/// the destination buffer, the lane shape, and the original scalar body
/// (cloned verbatim for the tail).
struct VectorPlan {
    induction: LocalId,
    iv_ty: HirType,
    lo: HirExpr,
    hi: HirExpr,
    inclusive: bool,
    range_signedness: axle_hir_core::verdict::RangeSignedness,
    dst: HirExpr,
    shape: VectorShape,
    /// The guards the vector main loop restates as prechecks.
    prechecks: Vec<OwedPrecheck>,
    body: HirBlock,
    span: Span,
}

impl VectorPlan {
    /// The span the vector main loop covers.
    fn lane_span(&self) -> LaneSpan<'_> {
        LaneSpan {
            lo: &self.lo,
            hi: &self.hi,
            inclusive: self.inclusive,
        }
    }
}

impl Vectorizer<'_> {
    /// What the lane choice reads about the target and the function.
    fn lane_target(&self) -> LaneTarget<'_> {
        LaneTarget {
            caps: self.caps,
            slots: &self.slots,
        }
    }

    /// `Some(Block{ vector_main; scalar_tail })` when `stmt` is a
    /// vectorisable `for` — either the element-wise store form
    /// (`d[i] = <expr in s[i]>`) or the integer-accumulator reduction
    /// (`acc = acc + <expr in s[i]>`); `None` otherwise. The two shapes
    /// are mutually exclusive (store targets `HirLValue::Index`, the
    /// reduction targets `HirLValue::Local`), so the store form is tried
    /// first and the reduction only when it declines.
    fn try_vectorize(&mut self, stmt: &HirStmt) -> Result<HirStmt, Refusal> {
        // A shape refusal says only "not this form", so when the reduction is
        // the attempt that got past the shape and refused the loop for a named
        // premise, its verdict is the one a reader can act on. Otherwise the
        // store form's stands, it being the form a `d[i] = …` loop reaches.
        let refused = match self.analyze(stmt) {
            Ok(plan) => return self.emit(plan),
            Err(refusal) => refusal,
        };
        let more_specific = refused.blocker == Blocker::LoopShapeNotVectorisable;
        match self.analyze_reduction(stmt) {
            Ok(plan) => self.emit_reduction(plan),
            Err(reduction)
                if more_specific && reduction.blocker != Blocker::LoopShapeNotVectorisable =>
            {
                Err(reduction)
            }
            Err(_) => Err(refused),
        }
    }

    /// Legality + classification. Returns a [`VectorPlan`] only for a
    /// same-index element-wise body whose RHS vectorises and whose
    /// bounds are pure and (if constant) above the trip threshold.
    fn analyze(&mut self, stmt: &HirStmt) -> Result<VectorPlan, Refusal> {
        let HirStmtKind::ForOf(HirForOfStmt {
            pattern,
            iterable,
            body,
            ..
        }) = &stmt.kind
        else {
            return Err(shape_refusal(NOT_A_FOR_OF_RANGE));
        };
        let induction = match pattern {
            HirForPattern::Identifier(id) => *id,
            HirForPattern::Destructure(_) => {
                return Err(Refusal {
                    blocker: Blocker::LoopNamesNoInduction,
                    detail: PATTERN_DESTRUCTURES_ITERATION,
                })
            }
        };
        let HirExprKind::RangeBinary(range) = &iterable.kind else {
            return Err(shape_refusal(NOT_A_RANGE));
        };
        if !is_pure_bound(&range.lo) || !is_pure_bound(&range.hi) {
            return Err(shape_refusal(BOUND_NOT_PURE));
        }
        // Single `d[i] = value` body, `i` the induction, `d` a buffer of
        // a SIMD lane type.
        let assign = body
            .single_assign()
            .ok_or(shape_refusal(BODY_NOT_SINGLE_INDEX_STORE))?;
        let HirLValue::Index {
            receiver,
            idx,
            check,
            len_source,
            ..
        } = &assign.target
        else {
            return Err(shape_refusal(DESTINATION_NOT_INDEXED));
        };
        if !idx.is_local(induction) {
            return Err(shape_refusal(DESTINATION_NOT_INDEXED_BY_INDUCTION));
        }
        // A buffer addressed through a pointer: an owned or borrowed pointer, or
        // a dynamic `T[]`, whose value is the pointer past its header. A fixed
        // `T[N]` is the storage itself and stays scalar.
        let dst = receiver.as_ref();
        if !(dst.ty.is_pointer_like() || dst.ty.is_dynamic_array()) {
            return Err(shape_refusal(DESTINATION_IS_FIXED_ARRAY));
        }
        let elem_ty = dst
            .ty
            .peel_indexable()
            .ok_or(shape_refusal(DESTINATION_ELEMENT_UNREADABLE))?
            .clone();
        let elem =
            VectorElem::from_hir_type(&elem_ty).ok_or(shape_refusal(NO_VECTOR_LANE_FOR_ELEMENT))?;
        // Picks the widest profitable lane count for the target, so it is
        // also the trip-count gate: `None` means "leave this loop scalar".
        let lanes =
            select_lanes(self.lane_target(), elem, LaneSpan::of_range(range)).ok_or(Refusal {
                blocker: Blocker::TripCountBelowVectorFloor,
                detail: NO_LANE_WIDTH_FILLS_TRIP_COUNT,
            })?;
        let shape = VectorShape::new(elem, lanes);
        // The RHS must vectorise into `Vec<elem, lanes>`; the check reuses
        // `build_vec` (the pattern's SSOT). `iv == induction` is a placeholder —
        // the rebuilt nodes are discarded, only the verdict and the buffers it
        // read are kept.
        let iv_ty = idx.ty.clone();
        let check_ctx = VecCtx {
            induction,
            iv: induction,
            iv_ty: iv_ty.clone(),
            elem_ty: elem_ty.clone(),
            shape,
        };
        let build = self
            .build_vec(&assign.value, &check_ctx)
            .ok_or(shape_refusal(RHS_NOT_A_SAME_INDEX_REBUILD))?;
        let mut buffers = build.buffers;
        buffers.push(IndexedBuffer {
            receiver: dst,
            check: check.value,
            len_source: *len_source,
        });
        let prechecks =
            owed_prechecks(&buffers, LaneSpan::of_range(range), &self.counts).ok_or(Refusal {
                blocker: Blocker::LoopStartNotANonNegativeLiteral,
                detail: PRECHECK_BOUNDS_ABOVE_ONLY,
            })?;
        Ok(VectorPlan {
            induction,
            iv_ty,
            lo: (*range.lo).clone(),
            hi: (*range.hi).clone(),
            inclusive: range.inclusive,
            range_signedness: range.signedness,
            dst: dst.clone(),
            shape,
            prechecks,
            body: body.clone(),
            span: stmt.span,
        })
    }
}

#[cfg(test)]
mod tests {
    use axle_hir_core::ids::HirNodeId;

    use super::*;

    fn lit(n: i128) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(n),
        )
    }

    fn local_expr(id: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Local(LocalId::new(id)),
        )
    }

    #[test]
    fn test_is_local_matches_only_same_id() {
        assert!(local_expr(2).is_local(LocalId::new(2)));
        assert!(!local_expr(2).is_local(LocalId::new(3)));
        assert!(!lit(2).is_local(LocalId::new(2)));
    }

    /// A program with no vectorisable loop must report `No`: the verdict drives
    /// the schedule's invalidation, so claiming `Yes` on an untouched program
    /// would make a dependent pass observe a change that never happened.
    #[test]
    fn test_run_reports_no_change_without_a_vectorisable_loop() {
        let mut program = HirProgram::new();
        assert_eq!(run(&mut program, SimdCapabilities::baseline()), Changed::No);
    }
}
