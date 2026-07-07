//! Auto-vectorisation of affine element-wise loops.
//!
//! Rewrites a scalar `for i of lo..hi { d[i] = <expr in s_k[i]> }` whose
//! body is a single same-index element-wise store into a **vectorised
//! main loop** (`SIMD_BASELINE_LANE_BITS`-wide steps) plus a **scalar
//! tail** for the `count % width` remainder. The element-wise vector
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
//! `BoundsCheckPolicy::Elided` — they are intentionally unchecked (the
//! caller is responsible for keeping `iv` within the buffer). The pass is
//! therefore **only** legal when the corresponding scalar access would
//! *also* have been `Elided`, meaning `hi ≤ static_buf_count(buf)` is
//! provable at compile time — for the destination store **and every
//! source load** `s[i]`. If any buffer has a `static_buf_count` (a
//! `malloc<T>(N)` local with constant `N`) and `hi` is not a literal
//! proven ≤ `N`, the scalar access would guard at runtime via
//! `axle_panic_oob`; vectorising it would silently replace that trap with
//! a heap over-read/overflow. The [`index_bounds_proven_safe`] predicate
//! enforces this over `{dst} ∪ {sources}` (the source receivers gathered
//! by [`collect_index_receivers`]): the pass leaves any loop scalar whose
//! runtime access guard would be dropped.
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
//! literals) [`is_profitable_trip`] cannot rule out `hi < lo`, so the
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
//! Covers map (`d[i] = s[i] ⊕ c`), zip-map (`d[i] = s1[i] ⊕ s2[i]`) and
//! AXPY (`d[i] = a*s1[i] + s2[i]`) — anything built from same-index
//! loads, loop-invariant scalar splats, and `+ - * /`. Pure-unary maps
//! (`d[i] = -s[i]`) need a vector unary op the HIR has no node for and
//! are left scalar. A constant trip count below
//! [`AUTOVEC_MIN_TRIP_COUNT`] is left scalar (not worth the tail); a
//! runtime trip count is always rewritten (the main loop runs zero
//! times for a small `n`).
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
//! `Local | Param | IntLiteral` by [`is_pure_bound`] and the body is a
//! single `Assign` ([`single_index_assign`]), so no duplicated node is
//! ever a `Call` — the only node kind keyed by id (`tail_call_sites`).
//! A future pass that keys non-`Call` nodes by `HirNodeId` must run
//! before `auto_vectorize` or account for this duplication.

mod emit;

use axle_common::limits::{AUTOVEC_MIN_TRIP_COUNT, SIMD_BASELINE_LANE_BITS};
use axle_diagnostics::Span;
use axle_hir::visitor::{walk_hir_block_mut, HirVisitMut};
use axle_hir::{
    HirAssignExpr, HirBlock, HirExpr, HirExprKind, HirForOfStmt, HirForPattern, HirLValue,
    HirLocal, HirProgram, HirStmt, HirStmtKind, HirType, LocalId, NodeIdAllocator, VectorElem,
    VectorShape,
};

/// Rewrite every vectorisable element-wise loop in the program.
pub(super) fn run(program: &mut HirProgram) {
    let mut ids = program.take_node_id_allocator();
    // Per-function so the vector main loop can register its own fresh
    // induction local in `f.locals` (the original `for-of` induction is
    // not a function-level writable slot, so it can't be reused as a
    // C-style loop counter). `f.locals` and `f.body` are disjoint
    // fields, so both borrow concurrently.
    for f in &mut program.functions {
        let mut v = Vectorizer {
            ids: &mut ids,
            locals: &mut f.locals,
        };
        v.visit_block(&mut f.body);
    }
    program.restore_node_id_allocator(ids);
}

struct Vectorizer<'a> {
    ids: &'a mut NodeIdAllocator,
    locals: &'a mut Vec<HirLocal>,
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
            if let Some(rewritten) = self.try_vectorize(&block.stmts[i]) {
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
    body: HirBlock,
    span: Span,
}

impl Vectorizer<'_> {
    /// `Some(Block{ vector_main; scalar_tail })` when `stmt` is a
    /// vectorisable element-wise `for`; `None` otherwise.
    fn try_vectorize(&mut self, stmt: &HirStmt) -> Option<HirStmt> {
        let plan = self.analyze(stmt)?;
        self.emit(plan)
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
        let HirLValue::Index { receiver, idx, .. } = &assign.target else {
            return None;
        };
        if !is_local(idx, induction) {
            return None;
        }
        let dst = receiver.as_ref();
        if !dst.ty.is_pointer_like() {
            return None;
        }
        let elem_ty = dst.ty.peel_indexable()?.clone();
        let elem = VectorElem::from_hir_type(&elem_ty)?;
        let lanes = SIMD_BASELINE_LANE_BITS / elem.bits();
        let shape = VectorShape::new(elem, lanes);
        // The RHS must vectorise into `Vec<elem, lanes>` form. The check
        // reuses `build_vec` (single source of truth for the pattern);
        // `iv == induction` here is a placeholder — the result is
        // discarded, only its `Some`/`None` legality verdict matters. The
        // discarded nodes advance the id allocator harmlessly (no
        // uniqueness invariant; see the module-level node-id contract).
        let iv_ty = idx.ty.clone();
        let check_ctx = VecCtx {
            induction,
            iv: induction,
            iv_ty: iv_ty.clone(),
            elem_ty: elem_ty.clone(),
            shape,
        };
        self.build_vec(&assign.value, &check_ctx)?;
        if !is_profitable_trip(&range.lo, &range.hi, range.inclusive, lanes) {
            return None;
        }
        // Safety precondition: the vector store AND every vector load are
        // `Elided`; only vectorise when each scalar access would also have
        // been `Elided` (i.e. `hi ≤ static_buf_count(buf)` is proven).
        // Otherwise the rewrite would silently drop a runtime
        // `axle_panic_oob` guard — on the destination store or on any
        // source load (see module-level `## Bounds-guard preservation`).
        if !index_bounds_proven_safe(dst, &range.hi, range.inclusive, self.locals) {
            return None;
        }
        let mut sources = Vec::new();
        collect_index_receivers(&assign.value, &mut sources);
        for src in sources {
            if !index_bounds_proven_safe(src, &range.hi, range.inclusive, self.locals) {
                return None;
            }
        }
        Some(VectorPlan {
            induction,
            iv_ty,
            lo: (*range.lo).clone(),
            hi: (*range.hi).clone(),
            inclusive: range.inclusive,
            range_signedness: range.signedness,
            dst: dst.clone(),
            shape,
            body: body.clone(),
            span: stmt.span,
        })
    }
}

/// Constant trip counts below [`AUTOVEC_MIN_TRIP_COUNT`] are not worth a
/// vector loop + tail; leave them scalar. A non-constant trip count is
/// always considered profitable (the tail handles a small remainder).
fn is_profitable_trip(lo: &HirExpr, hi: &HirExpr, inclusive: bool, lanes: u32) -> bool {
    let (Some(lo), Some(hi)) = (as_int_literal(lo), as_int_literal(hi)) else {
        return true;
    };
    let Some(span) = hi.checked_sub(lo) else {
        return false;
    };
    // An inclusive `lo..=i64::MAX` would overflow the `+1`, so treat the
    // degenerate span as not-profitable (left scalar) instead of
    // wrapping to a negative count.
    let count = if inclusive {
        let Some(c) = span.checked_add(1) else {
            return false;
        };
        c
    } else {
        span
    };
    count >= AUTOVEC_MIN_TRIP_COUNT as i64 && count >= lanes as i64
}

/// `true` for a loop bound this pass may duplicate across the main-loop
/// condition and the tail's lower bound without changing semantics: a
/// local read, a parameter, or an integer literal. Anything that could
/// carry a side effect (a call, an index, …) is rejected.
///
/// A `Local` bound is safe to duplicate because the loop body is a
/// single `d[i] = …` store ([`single_index_assign`]) — it reassigns no
/// local, so a bound local holds the same value across both the main
/// loop and the tail. If `single_index_assign` is ever widened to admit
/// multi-statement bodies, this assumption must be revisited.
fn is_pure_bound(expr: &HirExpr) -> bool {
    matches!(
        &expr.kind,
        HirExprKind::Local(_) | HirExprKind::Param(_) | HirExprKind::IntLiteral(_)
    )
}

fn is_local(expr: &HirExpr, id: LocalId) -> bool {
    matches!(&expr.kind, HirExprKind::Local(l) if *l == id)
}

fn as_int_literal(expr: &HirExpr) -> Option<i64> {
    match &expr.kind {
        HirExprKind::IntLiteral(n) => Some(*n),
        _ => None,
    }
}

/// Collect every `Index` receiver appearing in the vectorised RHS. Each
/// `s[i]` load becomes a `BoundsCheckPolicy::Elided` `VectorOp::Load`
/// exactly like the destination store, so a source whose scalar load
/// would have trapped must keep the loop scalar. The RHS shape is the one
/// [`Vectorizer::build_vec`] admits (same-index loads, splat leaves,
/// `+ - *`), so this walk mirrors that structure.
fn collect_index_receivers<'e>(expr: &'e HirExpr, out: &mut Vec<&'e HirExpr>) {
    match &expr.kind {
        HirExprKind::Index(ix) => {
            out.push(ix.receiver.as_ref());
            collect_index_receivers(&ix.idx, out);
        }
        HirExprKind::ArithBinary(ab) => {
            collect_index_receivers(&ab.lhs, out);
            collect_index_receivers(&ab.rhs, out);
        }
        _ => {}
    }
}

/// `true` when vectorising an indexed access to `buf` across `[lo, hi)` /
/// `[lo, hi]` cannot drop a runtime bounds guard that the scalar access
/// (store to the destination, or load from a source) would have emitted.
///
/// The vector `Load`/`Store` builtins are `BoundsCheckPolicy::Elided` by
/// contract. The scalar access on a `HeapOwned` buffer from
/// `malloc<T>(N)` is `Checked` when the index is not provably `< N`.
/// Vectorising such an access silently removes the `axle_panic_oob` trap.
///
/// The safe condition: either `buf` has no `static_buf_count` (its
/// scalar access was also unchecked — dynamic-size heap array, or a
/// borrow/arena ref) or `hi ≤ static_buf_count` is proven via constant
/// literals (the scalar access would have been `Elided` anyway).
/// Any other case is left scalar.
fn index_bounds_proven_safe(
    buf: &HirExpr,
    hi: &HirExpr,
    inclusive: bool,
    locals: &[HirLocal],
) -> bool {
    // Only `Local(id)` receivers have a `static_buf_count` we can read.
    let local_id = match &buf.kind {
        HirExprKind::Local(id) => *id,
        // Param / borrow / arena-ref: no static size tracked in this
        // pass — treat as safe (the scalar store itself was unchecked or
        // guarded elsewhere by a type-level contract).
        _ => return true,
    };
    let buf_count = match locals.iter().find(|l| l.id == local_id) {
        Some(l) => match l.static_buf_count {
            Some(n) => n,
            // No static count → the scalar store was not guard-elided
            // via `static_buf_count`; treat as safe.
            None => return true,
        },
        None => return true,
    };
    // The scalar store is `Elided` iff `hi` (exclusive upper bound of the
    // iteration) is a literal ≤ buf_count. For inclusive (`lo..=hi`),
    // the exclusive equivalent is `hi + 1`, so the condition is
    // `hi + 1 <= buf_count`, i.e. `hi < buf_count`.
    match as_int_literal(hi) {
        Some(h) if h >= 0 => {
            if inclusive {
                (h as u64) < buf_count
            } else {
                (h as u64) <= buf_count
            }
        }
        // `hi` is runtime or negative → cannot prove safety.
        _ => false,
    }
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
    use super::*;
    use axle_hir::{ArraySize, HirAssignExpr, HirLValue, HirNodeId, ParamId};

    // ── index_bounds_proven_safe ───────────────────────────────────────

    fn make_local_with_buf(id: u32, count: Option<u64>) -> HirLocal {
        HirLocal {
            id: LocalId::new(id),
            static_buf_count: count,
            ..HirLocal::default()
        }
    }

    fn local_expr_dyn(id: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Array {
                elem: Box::new(HirType::I32),
                size: ArraySize::Dynamic,
            },
            HirExprKind::Local(LocalId::new(id)),
        )
    }

    #[test]
    fn test_index_bounds_proven_safe_no_buf_count_is_safe() {
        // A local without static_buf_count: scalar store was not guarded
        // via static size → vectorisation does not drop any guard.
        let locals = vec![make_local_with_buf(0, None)];
        let dst = local_expr_dyn(0);
        assert!(
            index_bounds_proven_safe(&dst, &lit(16), false, &locals),
            "no static_buf_count → always safe to vectorise"
        );
    }

    #[test]
    fn test_index_bounds_proven_safe_hi_proven_within_buf_is_safe() {
        // buf size = 8, hi = 8 (exclusive), so scalar store was Elided → safe.
        let locals = vec![make_local_with_buf(0, Some(8))];
        let dst = local_expr_dyn(0);
        assert!(
            index_bounds_proven_safe(&dst, &lit(8), false, &locals),
            "hi == buf_count (exclusive) → scalar store was Elided → safe"
        );
    }

    #[test]
    fn test_index_bounds_proven_safe_hi_exceeds_buf_is_unsafe() {
        // buf size = 8, hi = 10 → scalar store was Checked → must not vectorise.
        let locals = vec![make_local_with_buf(0, Some(8))];
        let dst = local_expr_dyn(0);
        assert!(
            !index_bounds_proven_safe(&dst, &lit(10), false, &locals),
            "hi > buf_count → scalar store was Checked → unsafe to vectorise"
        );
    }

    #[test]
    fn test_index_bounds_proven_safe_runtime_hi_is_unsafe() {
        // Runtime hi cannot be proven ≤ buf_count → must leave scalar.
        let locals = vec![make_local_with_buf(0, Some(8))];
        let dst = local_expr_dyn(0);
        let runtime_hi = local_expr(1); // not a literal
        assert!(
            !index_bounds_proven_safe(&dst, &runtime_hi, false, &locals),
            "runtime hi with static_buf_count → cannot prove safety → must leave scalar"
        );
    }

    #[test]
    fn test_index_bounds_proven_safe_inclusive_hi_at_buf_minus_one_is_safe() {
        // Inclusive `0..=7` with buf_count = 8: last index is 7 < 8 → safe.
        let locals = vec![make_local_with_buf(0, Some(8))];
        let dst = local_expr_dyn(0);
        assert!(
            index_bounds_proven_safe(&dst, &lit(7), true, &locals),
            "inclusive hi=7 < buf_count=8 → safe"
        );
    }

    #[test]
    fn test_index_bounds_proven_safe_inclusive_hi_at_buf_count_is_unsafe() {
        // Inclusive `0..=8` with buf_count = 8: last index is 8, out of bounds.
        let locals = vec![make_local_with_buf(0, Some(8))];
        let dst = local_expr_dyn(0);
        assert!(
            !index_bounds_proven_safe(&dst, &lit(8), true, &locals),
            "inclusive hi == buf_count → out-of-bounds → unsafe"
        );
    }

    #[test]
    fn test_index_bounds_proven_safe_non_local_dst_is_safe() {
        // A Param dst has no static_buf_count tracked here → treated as safe.
        let locals = vec![];
        let param_dst = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Param(ParamId::new(0)),
        );
        assert!(
            index_bounds_proven_safe(&param_dst, &lit(100), false, &locals),
            "non-Local dst → treated as safe (no static_buf_count)"
        );
    }

    fn lit(n: i64) -> HirExpr {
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

    // ── is_profitable_trip ──────────────────────────────────────────

    #[test]
    fn test_is_profitable_trip_runtime_bounds_always_profitable() {
        // A non-literal bound has an unknown trip count — always rewrite
        // (the main loop simply runs zero times for a small runtime `n`).
        assert!(is_profitable_trip(&local_expr(0), &lit(100), false, 4));
        assert!(is_profitable_trip(&lit(0), &local_expr(1), false, 4));
    }

    #[test]
    fn test_is_profitable_trip_below_min_count_is_not_profitable() {
        // count = 4 < AUTOVEC_MIN_TRIP_COUNT (8): leave scalar.
        assert!(!is_profitable_trip(&lit(0), &lit(4), false, 4));
    }

    #[test]
    fn test_is_profitable_trip_at_min_count_is_profitable() {
        // count = 8 == AUTOVEC_MIN_TRIP_COUNT and >= lanes.
        assert_eq!(AUTOVEC_MIN_TRIP_COUNT, 8);
        assert!(is_profitable_trip(&lit(0), &lit(8), false, 4));
    }

    #[test]
    fn test_is_profitable_trip_count_below_lane_width_is_not_profitable() {
        // count = 10 >= min(8) but < lanes(16): a single vector step
        // can't even fill once, so it's not worth it.
        assert!(!is_profitable_trip(&lit(0), &lit(10), false, 16));
    }

    #[test]
    fn test_is_profitable_trip_inclusive_counts_the_endpoint() {
        // `0..=7` is 8 elements — profitable; `0..7` is 7 — not.
        assert!(is_profitable_trip(&lit(0), &lit(7), true, 4));
        assert!(!is_profitable_trip(&lit(0), &lit(7), false, 4));
    }

    #[test]
    fn test_is_profitable_trip_inclusive_max_does_not_overflow() {
        // `0..=i64::MAX` would overflow the `+1`; treated as
        // not-profitable rather than wrapping to a negative count.
        assert!(!is_profitable_trip(&lit(0), &lit(i64::MAX), true, 4));
    }

    #[test]
    fn test_is_profitable_trip_reversed_bounds_not_profitable() {
        // hi < lo — degenerate empty/negative span, left scalar.
        assert!(!is_profitable_trip(&lit(10), &lit(0), false, 4));
    }

    // ── pure bound / index predicates ───────────────────────────────

    #[test]
    fn test_is_pure_bound_accepts_local_param_literal_only() {
        assert!(is_pure_bound(&local_expr(0)));
        assert!(is_pure_bound(&lit(3)));
        let param = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Param(ParamId::new(0)),
        );
        assert!(is_pure_bound(&param));
    }

    #[test]
    fn test_is_pure_bound_rejects_side_effecting_expr() {
        let this = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::SelfExpr,
        );
        assert!(
            !is_pure_bound(&this),
            "anything that may carry an effect is rejected"
        );
    }

    #[test]
    fn test_is_local_matches_only_same_id() {
        assert!(is_local(&local_expr(2), LocalId::new(2)));
        assert!(!is_local(&local_expr(2), LocalId::new(3)));
        assert!(!is_local(&lit(2), LocalId::new(2)));
    }

    #[test]
    fn test_as_int_literal_extracts_only_literals() {
        assert_eq!(as_int_literal(&lit(-5)), Some(-5));
        assert_eq!(as_int_literal(&local_expr(0)), None);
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

    // ── source bounds ───────────────────────────────────────────────

    fn index_of(recv: HirExpr, idx: HirExpr) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Index(axle_hir::HirIndexExpr {
                receiver: Box::new(recv),
                idx: Box::new(idx),
                idx_signedness: axle_hir::IndexSignedness::default(),
                check: axle_hir::BoundsCheckPolicy::Checked,
            }),
        )
    }

    #[test]
    fn test_collect_index_receivers_gathers_all_sources() {
        // RHS `s[i] + t[i]` — both source receivers must be collected so
        // their bounds are proven alongside the destination.
        let rhs = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::ArithBinary(axle_hir::HirArithBinary {
                signedness: axle_hir::ScalarSignedness::default(),
                op: axle_hir::ArithOp::Add,
                lhs: Box::new(index_of(local_expr_dyn(1), local_expr(0))),
                rhs: Box::new(index_of(local_expr_dyn(2), local_expr(0))),
                unified_ty: HirType::I32,
            }),
        );
        let mut out = Vec::new();
        collect_index_receivers(&rhs, &mut out);
        assert_eq!(out.len(), 2, "both source receivers must be collected");
    }

    #[test]
    fn test_source_buffer_smaller_than_bound_is_unsafe() {
        // Destination is large but a source `s[8]` read with `hi = 100`
        // would over-read; the source must fail the bounds proof so the
        // loop stays scalar and keeps its `axle_panic_oob` trap.
        let locals = vec![make_local_with_buf(1, Some(8))];
        let src = local_expr_dyn(1);
        assert!(
            !index_bounds_proven_safe(&src, &lit(100), false, &locals),
            "source buffer smaller than hi → must leave the loop scalar"
        );
    }
}
