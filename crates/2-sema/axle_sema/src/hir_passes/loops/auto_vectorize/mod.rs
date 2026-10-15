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
//!   unconditionally, a float one only under [`axle_hir::FpMode::Fast`], since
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
//! widest shape. A constant trip count below `AUTOVEC_MIN_TRIP_COUNT`, or one no
//! width ≥ 2 fills (`is_profitable_trip`), stays scalar; a runtime trip count is
//! always profitable, the tail absorbing the remainder.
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
//! (`axle_hir::refresh_stmt_ids`).
//!
//! `counts` is `trusted_buf_counts` over the *pre-rewrite* body — the analysis
//! that clears a re-bound local's count runs later, so the raw field cannot
//! stand in for it here. `next_local_id` is seeded by `hir_passes::mint_seed`
//! because a `for-of` induction is bound to a phi with no backing `HirLocal`,
//! and published back onto the function when the walk ends.
//!
//! Descent is `walk_hir_block_mut`, bottom-up, so a new statement kind cannot
//! hide a loop from the pass; every candidate's verdict is recorded once through
//! `axle_hir::decision::record` under `Subject::Vectorisation`.

mod bounds;
mod emit;
mod legality;
mod node;
mod reduce;

use std::collections::HashMap;

use axle_common::SimdCapabilities;
use axle_diagnostics::Span;
use axle_hir::decision::{record, Blocker, Decision, Outcome, Subject};
use axle_hir::visitor::{walk_hir_block_mut, HirVisitMut};
use axle_hir::{
    FunctionId, HirAssignExpr, HirBlock, HirExpr, HirExprKind, HirForOfStmt, HirForPattern,
    HirLValue, HirLocal, HirNodeId, HirProgram, HirStmt, HirStmtKind, HirType, LocalId,
    NodeIdAllocator, Reason, VectorElem, VectorShape,
};
use axle_hir_facts::place::counts::trusted_buf_counts;

use crate::hir_passes;
use bounds::{owed_prechecks, IndexedBuffer, LaneSpan, OwedPrecheck};
use legality::{is_pure_bound, select_lanes};

/// Rewrite every vectorisable element-wise loop in the program, choosing
/// the lane count from what `caps` says the target executes natively.
pub(in crate::hir_passes) fn run(program: &mut HirProgram, caps: SimdCapabilities) {
    let mut ids = program.take_node_id_allocator();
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
        let counts = trusted_buf_counts(&f.body, &f.locals);
        let mut v = Vectorizer {
            ids: &mut ids,
            locals: &mut f.locals,
            function: f.id,
            counts,
            next_local,
            caps,
            fp_mode,
        };
        v.visit_block(&mut f.body);
        let next_local = v.next_local;
        f.next_local_id = f.next_local_id.max(next_local);
    }
    program.restore_node_id_allocator(ids);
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
        detail: "the function has no local id left to mint",
    }
}

/// The node a loop's decision is filed against.
///
/// A `HirStmt` carries no id, so the statement cannot be the site. The
/// iterable of a `for … of` and the test of a C-style `for` are the loop's own
/// expressions and identify it within its function.
fn loop_anchor(stmt: &HirStmt) -> Option<HirNodeId> {
    match &stmt.kind {
        HirStmtKind::ForOf(f) => Some(f.iterable.id),
        HirStmtKind::ForLoop(f) => f.condition.as_ref().map(|c| c.id),
        _ => None,
    }
}

struct Vectorizer<'a> {
    ids: &'a mut NodeIdAllocator,
    locals: &'a mut Vec<HirLocal>,
    /// The function being walked — the site every record this pass files names.
    function: FunctionId,
    /// The `static_buf_count`s this pass may read as a length — the map
    /// [`trusted_buf_counts`] builds over the bindings the body never re-binds.
    /// Fixed at entry: the analysis that clears a re-bound local's count runs
    /// later, so the raw field cannot stand in for it here.
    counts: HashMap<LocalId, u64>,
    /// Next free `LocalId.0` for this function, seeded past the ids that
    /// carry no `HirLocal` (the `for-of` inductions). Published back onto
    /// `HirFunction::next_local_id` when the walk ends.
    next_local: u32,
    /// Widest lane the target executes. A baseline host keeps the 128-bit
    /// shapes; AVX2 / AVX-512F hosts get 256 / 512-bit ones.
    caps: SimdCapabilities,
    /// Floating-point contract of the function being rewritten. `Contract`
    /// (the default) permits fusing a multiply-add into one `fma`.
    fp_mode: axle_hir::FpMode,
}

impl axle_hir::NodeBuilder for Vectorizer<'_> {
    fn node_ids(&mut self) -> &mut NodeIdAllocator {
        self.ids
    }
}

impl HirVisitMut for Vectorizer<'_> {
    fn visit_block(&mut self, block: &mut HirBlock) {
        // Bottom-up: vectorise inner loops before the enclosing block
        // inspects them. Descent is delegated to the central walker so
        // a new statement kind can't hide a loop from this pass.
        walk_hir_block_mut(self, block);
        for i in 0..block.stmts.len() {
            // Only a loop is a candidate; anything else is not a refusal.
            let candidate = matches!(
                block.stmts[i].kind,
                HirStmtKind::ForOf(_) | HirStmtKind::ForLoop(_)
            );
            let attempt = self.try_vectorize(&block.stmts[i]);
            if candidate {
                // The refusal carries both halves the line needs: the premise a
                // reader could supply, and the term that premise was missing at
                // *this* loop. Neither is recoverable here — `analyze` is the
                // only place that saw the loop's own shape.
                let (outcome, detail) = match &attempt {
                    Ok(_) => (
                        Outcome::Applied(Reason::LoopInvariantVerified),
                        "rewritten into a vector main loop with a scalar residual",
                    ),
                    Err(refusal) => (Outcome::Declined(refusal.blocker), refusal.detail),
                };
                // A `HirStmt` carries no id, so the loop's own iterable / test
                // is the node the decision is about.
                let site = loop_anchor(&block.stmts[i]);
                let function = self.function;
                record(move || Decision {
                    pass: "auto_vectorize",
                    function: Some(function),
                    node: site,
                    subject: Subject::Vectorisation,
                    outcome,
                    detail: detail.to_string(),
                });
            }
            if let Ok(mut rewritten) = attempt {
                // The rewrite clones the loop it replaces and reuses its parts —
                // the bound in the main range, the tail range and the aligned
                // trip count, the body in both loops — so every reuse would
                // carry one id on several nodes. One installation point, any
                // number of clone sites: the re-stamp belongs to the point.
                axle_hir::refresh_stmt_ids(&mut rewritten, self.ids);
                block.stmts[i] = rewritten;
            }
        }
    }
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
    range_signedness: axle_hir::RangeSignedness,
    dst: HirExpr,
    shape: VectorShape,
    /// The guards the vector main loop restates as prechecks.
    prechecks: Vec<OwedPrecheck>,
    body: HirBlock,
    span: Span,
}

impl Vectorizer<'_> {
    /// `Some(Block{ vector_main; scalar_tail })` when `stmt` is a
    /// vectorisable `for` — either the element-wise store form
    /// (`d[i] = <expr in s[i]>`) or the integer-accumulator reduction
    /// (`acc = acc + <expr in s[i]>`); `None` otherwise. The two shapes
    /// are mutually exclusive (store targets `HirLValue::Index`, the
    /// reduction targets `HirLValue::Local`), so the store form is tried
    /// first and the reduction only when it declines.
    fn try_vectorize(&mut self, stmt: &HirStmt) -> Result<HirStmt, Refusal> {
        // The store form is tried first because the two shapes are mutually
        // exclusive — it targets `HirLValue::Index`, the reduction a `Local`.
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
            return Err(shape_refusal("the loop is not a `for … of` over a range"));
        };
        let induction = match pattern {
            HirForPattern::Identifier(id) => *id,
            HirForPattern::Destructure(_) => {
                return Err(Refusal {
                    blocker: Blocker::LoopNamesNoInduction,
                    detail: "the pattern destructures the iteration value",
                })
            }
        };
        let HirExprKind::RangeBinary(range) = &iterable.kind else {
            return Err(shape_refusal(
                "the loop iterates something other than a range",
            ));
        };
        if !is_pure_bound(&range.lo) || !is_pure_bound(&range.hi) {
            return Err(shape_refusal(
                "a bound is not a literal, a local or a parameter, so it cannot be re-read once per shape",
            ));
        }
        // Single `d[i] = value` body, `i` the induction, `d` a buffer of
        // a SIMD lane type.
        let assign = single_index_assign(body)
            .ok_or(shape_refusal("the body is not one `d[i] = <expression>`"))?;
        let HirLValue::Index {
            receiver,
            idx,
            check,
            len_source,
            ..
        } = &assign.target
        else {
            return Err(shape_refusal(
                "the assignment target is not an indexed buffer",
            ));
        };
        if !is_local(idx, induction) {
            return Err(shape_refusal(
                "the destination is not indexed by the loop's own iteration variable",
            ));
        }
        // A buffer addressed through a pointer: an owned or borrowed pointer, or
        // a dynamic `T[]`, whose value is the pointer past its header. A fixed
        // `T[N]` is the storage itself and stays scalar.
        let dst = receiver.as_ref();
        if !(dst.ty.is_pointer_like() || dst.ty.is_dynamic_array()) {
            return Err(shape_refusal(
                "the destination is a fixed-size array, which is the storage itself",
            ));
        }
        let elem_ty = dst
            .ty
            .peel_indexable()
            .ok_or(shape_refusal(
                "the destination's element type could not be read",
            ))?
            .clone();
        let elem = VectorElem::from_hir_type(&elem_ty)
            .ok_or(shape_refusal("the element type has no vector lane form"))?;
        // Picks the widest profitable lane count for the target, so it is
        // also the trip-count gate: `None` means "leave this loop scalar".
        let lanes = select_lanes(self.caps, elem, &range.lo, &range.hi, range.inclusive).ok_or(
            Refusal {
                blocker: Blocker::TripCountBelowVectorFloor,
                detail: "no lane width this target executes fills the trip count",
            },
        )?;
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
            .ok_or(shape_refusal(
                "the right-hand side is not a same-index rebuild",
            ))?;
        let mut buffers = build.buffers;
        buffers.push(IndexedBuffer {
            receiver: dst,
            check: *check,
            len_source: *len_source,
        });
        let prechecks = owed_prechecks(
            &buffers,
            LaneSpan {
                lo: &range.lo,
                hi: &range.hi,
                inclusive: range.inclusive,
            },
            &self.counts,
        )
        .ok_or(Refusal {
            blocker: Blocker::LoopStartNotANonNegativeLiteral,
            detail: "a precheck bounds the span from above only, so the loop must start at a non-negative literal",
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

fn is_local(expr: &HirExpr, id: LocalId) -> bool {
    matches!(&expr.kind, HirExprKind::Local(l) if *l == id)
}

/// The single `d[i] = value` assignment of a one-statement loop body, or
/// `None` for any other body shape. Mirrors `array_idioms`.
fn single_index_assign(body: &HirBlock) -> Option<&HirAssignExpr> {
    if body.stmts.len() != 1 || body.result.is_some() {
        return None;
    }
    match &body.stmts[0].kind {
        HirStmtKind::Expression(e) => match &e.kind {
            HirExprKind::Assign(a) => Some(a),
            _ => None,
        },
        _ => None,
    }
}
#[cfg(test)]
mod tests {
    use axle_hir::{HirAssignExpr, HirLValue, HirNodeId};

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

    fn assign_stmt() -> HirStmt {
        let e = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Local(LocalId::new(0)),
                value: Box::new(lit(1)),
            }),
        );
        HirStmt::new(HirStmtKind::Expression(e), Span::dummy())
    }

    #[test]
    fn test_is_local_matches_only_same_id() {
        assert!(is_local(&local_expr(2), LocalId::new(2)));
        assert!(!is_local(&local_expr(2), LocalId::new(3)));
        assert!(!is_local(&lit(2), LocalId::new(2)));
    }

    // ── single_index_assign ─────────────────────────────────────────

    #[test]
    fn test_single_index_assign_some_for_one_assign_stmt() {
        let body = HirBlock::new(vec![assign_stmt()], Span::dummy());
        assert!(single_index_assign(&body).is_some());
    }

    #[test]
    fn test_single_index_assign_none_for_multi_stmt_or_result_or_non_assign() {
        // two statements
        let two = HirBlock::new(vec![assign_stmt(), assign_stmt()], Span::dummy());
        assert!(single_index_assign(&two).is_none());
        // a trailing result expression
        let with_result = HirBlock::with_result(vec![assign_stmt()], lit(0), Span::dummy());
        assert!(single_index_assign(&with_result).is_none());
        // a single non-assign expression statement
        let non_assign = HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Expression(lit(1)), Span::dummy())],
            Span::dummy(),
        );
        assert!(single_index_assign(&non_assign).is_none());
    }
}
