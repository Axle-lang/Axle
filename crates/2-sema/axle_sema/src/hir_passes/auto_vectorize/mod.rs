//! Auto-vectorisation of affine element-wise loops.
//!
//! Rewrites a scalar `for i of lo..hi { d[i] = <expr in s_k[i]> }` whose
//! body is a single same-index element-wise store into a **vectorised
//! main loop** plus a **scalar tail** for the `count % width` remainder.
//! The lane width is the widest register the target executes that the
//! trip count actually fills ([`legality::select_lanes`]): 128-bit on a
//! baseline host, 256-bit on AVX2, 512-bit on AVX-512F. The element-wise vector
//! arithmetic lowers through the existing `VectorBuiltin` load/store and
//! the Vec-typed `ArithBinary` path (`ops::arith::arith_vector`), so
//! codegen learns nothing new — sema decides, codegen transcribes.
//!
//! ## Why it is sound without an alias / dependence analysis
//!
//! The pass only fires when **every** indexed access in the body uses
//! the induction `i` *unshifted* (`s[i]`, never `s[i-1]` / `s[j]`) and
//! `i` never appears as a value (only as an index). Such a body has no
//! loop-carried dependence — lane `i` reads and writes only column `i`
//! — so the lanes are independent regardless of whether the destination
//! aliases a source (`d[i] = d[i] + s[i]` is fine). The one shape that
//! would be unsafe, two buffers overlapping at a *non-zero* offset, is
//! not expressible from Axle source (no pointer slicing), so same-index
//! element-wise is unconditionally safe.
//!
//! ## Bounds-guard preservation (the critical precondition)
//!
//! The vector `Load`/`Store` builtins are always emitted with
//! `BoundsCheckPolicy::Elided` — they are intentionally unchecked. Every
//! buffer the loop indexes — the destination and each source the rebuild
//! reads (`VecBuild::buffers`, collected by the walk that builds the vector
//! value, so no admitted shape escapes) — is asked what its scalar access was
//! stamped ([`bounds`]). An access that emitted no guard owes nothing; one
//! that did is restated as a `HirBoundsPrecheck` on the vector main loop
//! against the end of the span the lanes cover, which traps exactly when the
//! scalar loop would have trapped inside that span. A precheck bounds from
//! above only, so an owed guard with a start that could be negative leaves
//! the loop scalar.
//!
//! The `n_vec` computation evaluates `hi - lo` in the induction type.
//! This assumes the bounds fit that type without the subtraction
//! overflowing — the same precondition the original `for i of lo..hi`
//! already relies on (a span wider than the induction type can hold is
//! an already-degenerate loop). For the common non-negative array-index
//! bounds this never overflows.
//!
//! ## Degenerate runtime span (`hi < lo`) stays iso-semantic
//!
//! A scalar `for i of lo..hi` with `hi < lo` runs zero times; the
//! rewrite must preserve that. For a runtime span (`lo`/`hi` not both
//! literals) `legality::is_profitable_trip` cannot rule out `hi < lo`, so the
//! emitted machine must neutralise both halves on its own:
//!
//! - The vector main loop's guard is `iv < n_vec` with
//!   `n_vec = lo + ((hi - lo [+1]) / width) * width`. When `hi < lo`,
//!   `hi - lo` is negative, the signed `/ width` truncates toward zero,
//!   and `n_vec ≤ lo`. The guard `iv < n_vec` is false on the first
//!   iteration (`iv` starts at `lo`), so the vector loop runs zero times.
//! - The scalar tail iterates `n_vec..hi`. Since `n_vec ≤ lo` and
//!   `hi < lo`, this range is `low..lower` ⇒ empty.
//!
//! Both halves therefore run zero times, matching the scalar loop. This
//! neutralisation rests on the signed-division truncation in
//! `emit`'s `build_n_vec`; a future change that recomputed the span as
//! unsigned would break the degenerate case and must keep this invariant
//! (locked by the `vectorize_degenerate_runtime_range` sample).
//!
//! ## Scope
//!
//! Two body shapes are recognised:
//!
//! - **Element-wise store** (this module + [`emit`]): map
//!   (`d[i] = s[i] ⊕ c`), zip-map (`d[i] = s1[i] ⊕ s2[i]`) and AXPY
//!   (`d[i] = a*s1[i] + s2[i]`) — anything built from same-index loads,
//!   loop-invariant scalar splats, and `+ - * /`. Integer negation
//!   (`d[i] = -s[i]`) rides along as `0 - x`, exact under wraparound;
//!   float negation stays scalar (`0.0 - x` differs from `-x` at `+0.0`).
//!   The destination is addressed through a pointer — a dynamic `T[]` or an
//!   owned / borrowed pointer; a fixed `T[N]` stays scalar.
//! - **Accumulator reduction** ([`reduce`]): `acc = acc + <expr in
//!   s[i]>` over a scalar accumulator local, lowered to a vector
//!   accumulator plus a `.sum()` horizontal fold and a seeded scalar
//!   tail. `+` only — the cross-lane fold reassociates the sum, exact
//!   for a two's-complement integer accumulator unconditionally; a
//!   float accumulator vectorises only under the enclosing function's
//!   own `FpMode::Fast` (the reassociation opt-in), staying scalar
//!   under the default `FpMode::Contract` and under `FpMode::Strict`.
//!
//! A constant trip count too small to fill even a baseline vector is left
//! scalar (not worth the tail); a runtime trip count is always rewritten
//! (the main loop runs zero times for a small `n`). Symmetrically, a
//! constant trip count that is an exact multiple of the width is rewritten
//! **without** a residual (`legality::tail_is_statically_empty`): the
//! vector loop covers the whole span, and the residual is not free — it is
//! built with `bounds_prechecks: Vec::new()`, so every access in the cloned
//! body keeps a runtime guard and a panic block no later pass revisits.
//!
//! Pipeline placement: `run_post_check`, after `monotonic_break` and
//! before `slot_class` — `slot_class` then observes the vector loop's
//! fresh induction assignments and keeps that local `Alloca`.
//!
//! The classification lives here; the HIR construction of the rewritten
//! loop lives in [`emit`].
//!
//! ## `HirNodeId` duplication contract
//!
//! The rewrite clones the bound expressions (`lo` / `hi`) and the
//! original body into several places — the main-loop init, both
//! `build_n_vec` evaluations, the tail range, and the tail body — so the
//! original parser-assigned `HirNodeId`s appear more than once in the
//! final HIR. No `HirNodeId` uniqueness invariant is enforced
//! (`assert_well_formed` doesn't check it), and this is safe for every
//! current consumer because: `lo`/`hi` are pinned to
//! `Local | Param | IntLiteral` by `legality::is_pure_bound` and the body is a
//! single `Assign` ([`single_index_assign`]), so no duplicated node is
//! ever a `Call` — the only node kind keyed by id (`tail_call_sites`).
//! A future pass that keys non-`Call` nodes by `HirNodeId` must run
//! before `auto_vectorize` or account for this duplication.
//!
//! A `const`-global range bound reaches that gate as an `IntLiteral`:
//! `hir_passes::const_fold` substitutes every integer global read on the
//! codegen path.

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
    HirAssignExpr, HirBlock, HirExpr, HirExprKind, HirForOfStmt, HirForPattern, HirLValue,
    HirLocal, HirProgram, HirStmt, HirStmtKind, HirType, LocalId, NodeIdAllocator, Reason,
    VectorElem, VectorShape,
};
use axle_hir_facts::place::counts::trusted_buf_counts;

use crate::hir_passes;
use bounds::{owed_prechecks, IndexedBuffer, LaneSpan, OwedPrecheck};
use legality::{is_pure_bound, select_lanes};

/// Rewrite every vectorisable element-wise loop in the program, choosing
/// the lane count from what `caps` says the target executes natively.
pub(super) fn run(program: &mut HirProgram, caps: SimdCapabilities) {
    let mut ids = program.take_node_id_allocator();
    // Per-function so the vector main loop can register its own fresh
    // induction local in `f.locals` (the original `for-of` induction is
    // not a function-level writable slot, so it can't be reused as a
    // C-style loop counter). `f.locals` and `f.body` are disjoint
    // fields, so both borrow concurrently.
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

struct Vectorizer<'a> {
    ids: &'a mut NodeIdAllocator,
    locals: &'a mut Vec<HirLocal>,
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
                let won = attempt.is_some();
                record(move || Decision {
                    pass: "auto_vectorize",
                    function: None,
                    node: None,
                    subject: Subject::Vectorisation,
                    outcome: if won {
                        Outcome::Applied(Reason::LoopInvariantVerified)
                    } else {
                        // The legality gate refused: the trip count is not a
                        // profitable multiple, a bound is not duplicable, or an
                        // access could not be proven in range.
                        Outcome::Declined(Blocker::TripCountUnknown)
                    },
                    detail: "loop vectorisation legality".to_string(),
                });
            }
            if let Some(mut rewritten) = attempt {
                // The rewrite reads the loop it replaces and reuses its parts —
                // the bound in the main range, in the tail range and in the
                // aligned trip count; the body in both loops. Every such reuse is
                // a plain clone, so the output carried one id on several nodes,
                // and program-wide node-id uniqueness is what the identity-keyed
                // analyses rest on.
                //
                // Re-stamping the finished statement once, here, is what makes
                // that unforgettable: the pass has one installation point and any
                // number of clone sites, so the invariant belongs to the point,
                // not to each site. The statement it replaces is discarded, so no
                // fact needs to follow the original ids.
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
    fn try_vectorize(&mut self, stmt: &HirStmt) -> Option<HirStmt> {
        if let Some(plan) = self.analyze(stmt) {
            return self.emit(plan);
        }
        let plan = self.analyze_reduction(stmt)?;
        self.emit_reduction(plan)
    }

    /// Legality + classification. Returns a [`VectorPlan`] only for a
    /// same-index element-wise body whose RHS vectorises and whose
    /// bounds are pure and (if constant) above the trip threshold.
    fn analyze(&mut self, stmt: &HirStmt) -> Option<VectorPlan> {
        let HirStmtKind::ForOf(HirForOfStmt {
            pattern,
            iterable,
            body,
            ..
        }) = &stmt.kind
        else {
            return None;
        };
        let induction = match pattern {
            HirForPattern::Identifier(id) => *id,
            HirForPattern::Destructure(_) => return None,
        };
        let HirExprKind::RangeBinary(range) = &iterable.kind else {
            return None;
        };
        if !is_pure_bound(&range.lo) || !is_pure_bound(&range.hi) {
            return None;
        }
        // Single `d[i] = value` body, `i` the induction, `d` a buffer of
        // a SIMD lane type.
        let assign = single_index_assign(body)?;
        let HirLValue::Index {
            receiver,
            idx,
            check,
            len_source,
            ..
        } = &assign.target
        else {
            return None;
        };
        if !is_local(idx, induction) {
            return None;
        }
        // A buffer addressed through a pointer: an owned or borrowed pointer, or
        // a dynamic `T[]`, whose value is the pointer past its header. A fixed
        // `T[N]` is the storage itself and stays scalar.
        let dst = receiver.as_ref();
        if !(dst.ty.is_pointer_like() || dst.ty.is_dynamic_array()) {
            return None;
        }
        let elem_ty = dst.ty.peel_indexable()?.clone();
        let elem = VectorElem::from_hir_type(&elem_ty)?;
        // Picks the widest profitable lane count for the target, so it is
        // also the trip-count gate: `None` means "leave this loop scalar".
        let lanes = select_lanes(self.caps, elem, &range.lo, &range.hi, range.inclusive)?;
        let shape = VectorShape::new(elem, lanes);
        // The RHS must vectorise into `Vec<elem, lanes>` form. The check
        // reuses `build_vec` (single source of truth for the pattern);
        // `iv == induction` here is a placeholder — the rebuilt nodes are
        // discarded and only the verdict plus the buffers it read are
        // kept. The discarded nodes advance the id allocator harmlessly
        // (no uniqueness invariant; see the module-level node-id contract).
        let iv_ty = idx.ty.clone();
        let check_ctx = VecCtx {
            induction,
            iv: induction,
            iv_ty: iv_ty.clone(),
            elem_ty: elem_ty.clone(),
            shape,
        };
        let build = self.build_vec(&assign.value, &check_ctx)?;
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
        )?;
        Some(VectorPlan {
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
