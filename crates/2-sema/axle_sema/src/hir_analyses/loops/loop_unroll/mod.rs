//! Stamp `meta.unroll_directive` (`LoopUnrollDirective`) on every loop
//! statement (for-of, for-loop, while, do-while). Combines the
//! source-level `@vectorize(...)` annotation with the heuristic
//! detectors so codegen reads a single stamped directive per loop.
//!
//! Decision priority:
//!
//!   1. Source-level `@vectorize` (always wins).
//!   2. for-of: small `0..K` trip count + heavy inner loop
//!      → `Disable`.
//!   3. for-of with `Identifier` pattern + non-affine indexed read, in a
//!      body that is small and call-free (`boost_cost`)
//!      → `Boost(RANDOM_ACCESS_UNROLL_FACTOR)`.
//!   4. for: the vector main loop `auto_vectorize` emitted
//!      → `Boost(AUTOVEC_INTERLEAVE_FACTOR)`.
//!   5. while/do-while/for: strided-scatter shape → `NoVectorize`.
//!   6. Default → `Inherit`.
//!
//! This pass runs after the `auto_vectorize` transform and overwrites
//! whatever `meta.unroll_directive` a loop carries, so it — not the
//! transform — is where the vector loop's interleave factor is decided.

mod boost_cost;
mod nested;
mod random_access;
mod small_unroll;
mod strided;
mod vector_main;

use std::num::NonZeroU32;

use axle_common::limits::{
    AUTOVEC_INTERLEAVE_FACTOR, AUTOVEC_MIN_TRIP_COUNT, RANDOM_ACCESS_UNROLL_FACTOR,
};
use axle_hir::decision::{record, Blocker, Decision, Outcome, Subject};
use axle_hir::visitor::{walk_hir_stmt_mut, HirVisitMut};
use axle_hir::{
    HirBlock, HirExpr, HirForPattern, HirNodeId, HirProgram, HirStmt, HirStmtKind, HirTripCount,
    LoopUnrollDirective, Reason,
};

/// Walk every function body and stamp `meta.unroll_directive` on
/// each loop statement.
pub(crate) fn run(program: &mut HirProgram) {
    let mut annotator = LoopAnnotator;
    for f in program.functions.iter_mut() {
        annotator.visit_block(&mut f.body);
    }
}

/// File the unroll verdict and pass it through.
///
/// One hook at the four stamp sites rather than eleven at the `return`s of the
/// deciding functions: the verdict is a value, so recording it where it lands
/// covers every path by construction and leaves the deciding functions pure —
/// a hook per exit would both bury them and be one omission away from silence.
fn note(node: Option<HirNodeId>, directive: LoopUnrollDirective) -> LoopUnrollDirective {
    let (outcome, detail) = match directive {
        LoopUnrollDirective::Source(_) => (
            Outcome::Applied(Reason::Conservative),
            "an `@unroll` annotation decides it",
        ),
        LoopUnrollDirective::Boost(_) => (
            Outcome::Applied(Reason::StaticRangeBelowLength),
            "the body's shape earns a raised factor",
        ),
        // The three refusals are three different next steps: give the loop a
        // known trip count, take the call out of the body, or accept that a
        // vector-hostile body will not be widened.
        LoopUnrollDirective::Disable => (
            Outcome::Declined(Blocker::LoopContainsCall),
            "the body holds something unrollable",
        ),
        LoopUnrollDirective::NoVectorize => (
            Outcome::Declined(Blocker::OperandIntervalTooWide),
            "the body's accesses are not vectorisable",
        ),
        LoopUnrollDirective::Inherit => (
            Outcome::Declined(Blocker::TripCountUnknown),
            "nothing raises or lowers the backend's own default",
        ),
    };
    record(move || Decision {
        pass: "loop_unroll",
        function: None,
        node,
        subject: Subject::TripCount,
        outcome,
        detail: detail.to_string(),
    });
    directive
}

struct LoopAnnotator;

impl HirVisitMut for LoopAnnotator {
    fn visit_stmt(&mut self, stmt: &mut HirStmt) {
        match &mut stmt.kind {
            HirStmtKind::While(w) => {
                w.meta.unroll_directive = note(
                    Some(w.condition.id),
                    decide_no_induction(w.meta.vectorize_hint, &w.body, w.meta.trip_count),
                );
            }
            HirStmtKind::DoWhile(dw) => {
                dw.meta.unroll_directive = note(
                    Some(dw.condition.id),
                    decide_no_induction(dw.meta.vectorize_hint, &dw.body, dw.meta.trip_count),
                );
            }
            HirStmtKind::ForLoop(fl) => {
                // A C-style `for` has no for-of induction local, so the
                // random-access/small-unroll combo never applies; the
                // strided-scatter shape does not need one and still runs.
                fl.meta.unroll_directive = note(
                    // `for (;;)` carries neither, and a fabricated id would
                    // point the reader at somebody else's node.
                    fl.condition
                        .as_ref()
                        .map(|c| c.id)
                        .or_else(|| fl.update.as_ref().map(|u| u.id)),
                    decide_no_induction(fl.meta.vectorize_hint, &fl.body, fl.meta.trip_count),
                );
            }
            HirStmtKind::ForOf(fo) => {
                let induction = match &fo.pattern {
                    HirForPattern::Identifier(id) => Some(*id),
                    _ => None,
                };
                fo.meta.unroll_directive = note(
                    Some(fo.iterable.id),
                    decide_for_with_induction(
                        fo.meta.vectorize_hint,
                        &fo.iterable,
                        &fo.body,
                        induction,
                        fo.meta.trip_count,
                    ),
                );
            }
            _ => {}
        }
        // Canonical descent stamps every nested loop — loop bodies,
        // branch arms, and loops in block-expression tail positions.
        walk_hir_stmt_mut(self, stmt);
    }
}

/// `true` when the loop is proven to run fewer times than a vector rewrite
/// needs to pay for itself.
///
/// Reads the bound `trip_count` stamped rather than re-deriving one, and reads
/// the same threshold `auto_vectorize` gates its own rewrite on
/// ([`AUTOVEC_MIN_TRIP_COUNT`]) — one number, so "too small to vectorise" cannot
/// mean two things. An unproven loop (`Unknown`) is not short: the default is to
/// leave the back end alone.
fn too_short_to_vectorize(trip_count: HirTripCount) -> bool {
    match trip_count {
        HirTripCount::Unknown => false,
        HirTripCount::AtMost(n) => u64::from(n.get()) < AUTOVEC_MIN_TRIP_COUNT,
    }
}

/// Decision for `while` / `do-while` / `for`: no induction-local
/// available, so the random-access / small-unroll combo never
/// triggers. The auto-vectorised main loop and strided-scatter apply.
fn decide_no_induction(
    source: Option<axle_common::VectorizeHint>,
    body: &HirBlock,
    trip_count: HirTripCount,
) -> LoopUnrollDirective {
    if let Some(h) = source {
        return LoopUnrollDirective::Source(h);
    }
    // Asking for several iterations in flight breaks the serial
    // load → arithmetic → store chain LLVM otherwise refuses to interleave.
    // Tested after the vector-main check so the loop `auto_vectorize` emitted
    // is never disabled — both fire at the same threshold.
    if too_short_to_vectorize(trip_count) {
        return LoopUnrollDirective::NoVectorize;
    }
    if vector_main::is_vector_main_body(body) {
        // `AUTOVEC_INTERLEAVE_FACTOR` is pinned non-zero by a
        // `const _: () = assert!` in `axle_common::limits`.
        return LoopUnrollDirective::Boost(
            NonZeroU32::new(AUTOVEC_INTERLEAVE_FACTOR)
                .expect("AUTOVEC_INTERLEAVE_FACTOR is nonzero"),
        );
    }
    if strided::is_strided_scatter(body) {
        return LoopUnrollDirective::NoVectorize;
    }
    LoopUnrollDirective::Inherit
}

/// Decision for `for-of`: the source hint always wins; if absent, the
/// (small-trip + nested) combo disables unroll; else a non-affine
/// indexed read with a known induction local boosts unroll, unless the body
/// is large or holds a call; else default.
fn decide_for_with_induction(
    source: Option<axle_common::VectorizeHint>,
    iterable: &HirExpr,
    body: &HirBlock,
    induction: Option<axle_hir::LocalId>,
    trip_count: HirTripCount,
) -> LoopUnrollDirective {
    if let Some(h) = source {
        return LoopUnrollDirective::Source(h);
    }
    if too_short_to_vectorize(trip_count) {
        return LoopUnrollDirective::NoVectorize;
    }
    if small_unroll::is_small_const_zero_to_n(iterable) && nested::contains_heavy_inner_loop(body) {
        return LoopUnrollDirective::Disable;
    }
    if let Some(ind) = induction {
        if random_access::has_non_affine_indexed_read(body, ind)
            && boost_cost::body_earns_boost(body)
        {
            // `RANDOM_ACCESS_UNROLL_FACTOR` is pinned non-zero by a
            // `const _: () = assert!` in `axle_common::limits`, so the
            // `NonZeroU32` build cannot fail.
            return LoopUnrollDirective::Boost(
                NonZeroU32::new(RANDOM_ACCESS_UNROLL_FACTOR)
                    .expect("RANDOM_ACCESS_UNROLL_FACTOR is non-zero"),
            );
        }
    }
    LoopUnrollDirective::Inherit
}

#[cfg(test)]
mod tests {
    use axle_common::limits::RANDOM_ACCESS_BOOST_BODY_COST_MAX;
    use axle_common::VectorizeHint;
    use axle_diagnostics::Span;
    use axle_hir::{
        AccessBytes, BoundsCheckPolicy, HirExprKind, HirIndexExpr, HirLenSource, HirNodeId,
        HirRangeBinary, HirType, IndexSignedness, LocalId, RangeSignedness,
    };

    use super::*;

    fn expr(kind: axle_hir::HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::dummy(), HirType::I64, kind)
    }

    fn local(id: u32) -> HirExpr {
        expr(HirExprKind::Local(LocalId::new(id)))
    }

    fn empty_body() -> HirBlock {
        HirBlock::new(vec![], Span::dummy())
    }

    /// A body holding `arr[v]` with `v != induction` — drives the
    /// random-access boost when no source hint is present.
    fn random_access_body() -> HirBlock {
        let read = expr(HirExprKind::Index(HirIndexExpr {
            receiver: Box::new(local(2)),
            idx: Box::new(local(1)),
            idx_signedness: IndexSignedness::Signed,
            check: BoundsCheckPolicy::Checked,
            len_source: HirLenSource::Unknown,
            bytes: AccessBytes::default(),
        }));
        HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Expression(read), Span::dummy())],
            Span::dummy(),
        )
    }

    fn range_0_to(n: i128) -> HirExpr {
        expr(HirExprKind::RangeBinary(HirRangeBinary {
            inclusive: false,
            lo: Box::new(expr(HirExprKind::IntLiteral(0))),
            hi: Box::new(expr(HirExprKind::IntLiteral(n))),
            signedness: RangeSignedness::MixedSigned,
        }))
    }

    #[test]
    fn test_decide_for_with_induction_source_hint_wins_over_heuristic() {
        // A source `@vectorize` beats the random-access boost the body
        // would otherwise trigger.
        let d = decide_for_with_induction(
            Some(VectorizeHint::Enable),
            &range_0_to(100),
            &random_access_body(),
            Some(LocalId::new(0)),
            HirTripCount::Unknown,
        );
        assert_eq!(d, LoopUnrollDirective::Source(VectorizeHint::Enable));
    }

    #[test]
    fn test_decide_for_with_induction_random_access_boosts() {
        let d = decide_for_with_induction(
            None,
            &range_0_to(100),
            &random_access_body(),
            Some(LocalId::new(0)),
            HirTripCount::Unknown,
        );
        let factor =
            NonZeroU32::new(RANDOM_ACCESS_UNROLL_FACTOR).expect("factor is non-zero in test");
        assert_eq!(d, LoopUnrollDirective::Boost(factor));
    }

    /// `random_access_body` followed by enough filler statements to pass the
    /// boost's cost bound.
    fn large_random_access_body() -> HirBlock {
        let mut body = random_access_body();
        let filler = RANDOM_ACCESS_BOOST_BODY_COST_MAX as usize;
        body.stmts.extend((0..filler).map(|_| {
            HirStmt::new(
                HirStmtKind::Expression(expr(HirExprKind::IntLiteral(1))),
                Span::dummy(),
            )
        }));
        body
    }

    /// `random_access_body` followed by a call to a non-vector target.
    fn random_access_body_with_call() -> HirBlock {
        use axle_hir::{CallEffect, FunctionId, HirCallExpr, HirCallTarget};
        let call = expr(HirExprKind::Call(HirCallExpr {
            target: HirCallTarget::Function(FunctionId::new(0)),
            args: Vec::new(),
            callee_span: Span::dummy(),
            effect: CallEffect::default(),
        }));
        let mut body = random_access_body();
        body.stmts
            .push(HirStmt::new(HirStmtKind::Expression(call), Span::dummy()));
        body
    }

    #[test]
    fn test_decide_for_with_induction_large_body_does_not_boost() {
        let d = decide_for_with_induction(
            None,
            &range_0_to(100),
            &large_random_access_body(),
            Some(LocalId::new(0)),
            HirTripCount::Unknown,
        );
        assert_eq!(d, LoopUnrollDirective::Inherit);
    }

    #[test]
    fn test_decide_for_with_induction_body_with_call_does_not_boost() {
        let d = decide_for_with_induction(
            None,
            &range_0_to(100),
            &random_access_body_with_call(),
            Some(LocalId::new(0)),
            HirTripCount::Unknown,
        );
        assert_eq!(d, LoopUnrollDirective::Inherit);
    }

    #[test]
    fn test_decide_for_with_induction_source_hint_wins_over_large_body() {
        let d = decide_for_with_induction(
            Some(VectorizeHint::Enable),
            &range_0_to(100),
            &large_random_access_body(),
            Some(LocalId::new(0)),
            HirTripCount::Unknown,
        );
        assert_eq!(d, LoopUnrollDirective::Source(VectorizeHint::Enable));
    }

    #[test]
    fn test_decide_for_with_induction_plain_loop_inherits() {
        let d = decide_for_with_induction(
            None,
            &range_0_to(100),
            &empty_body(),
            Some(LocalId::new(0)),
            HirTripCount::Unknown,
        );
        assert_eq!(d, LoopUnrollDirective::Inherit);
    }

    #[test]
    fn test_decide_no_induction_source_hint_wins() {
        let d = decide_no_induction(
            Some(VectorizeHint::Disable),
            &empty_body(),
            HirTripCount::Unknown,
        );
        assert_eq!(d, LoopUnrollDirective::Source(VectorizeHint::Disable));
    }

    #[test]
    fn test_decide_no_induction_plain_loop_inherits() {
        let d = decide_no_induction(None, &empty_body(), HirTripCount::Unknown);
        assert_eq!(d, LoopUnrollDirective::Inherit);
    }

    /// The vector main loop `auto_vectorize` emits is latency-bound with
    /// one op per iteration; it gets the interleave boost.
    #[test]
    fn test_decide_no_induction_boosts_the_vector_main_loop() {
        use axle_hir::{CallEffect, HirCallExpr, HirCallTarget, VectorElem, VectorOp, VectorShape};
        let store = expr(HirExprKind::Call(HirCallExpr {
            target: HirCallTarget::VectorBuiltin {
                shape: VectorShape::new(VectorElem::F32, 4),
                op: VectorOp::Store,
            },
            args: Vec::new(),
            callee_span: Span::dummy(),
            effect: CallEffect::default(),
        }));
        let body = HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Expression(store), Span::dummy())],
            Span::dummy(),
        );
        let factor =
            NonZeroU32::new(AUTOVEC_INTERLEAVE_FACTOR).expect("factor is non-zero in test");
        assert_eq!(
            decide_no_induction(None, &body, HirTripCount::Unknown),
            LoopUnrollDirective::Boost(factor),
        );
    }

    /// A source `@vectorize` still outranks the interleave boost.
    #[test]
    fn test_decide_no_induction_source_hint_wins_over_vector_main_boost() {
        use axle_hir::{CallEffect, HirCallExpr, HirCallTarget, VectorElem, VectorOp, VectorShape};
        let store = expr(HirExprKind::Call(HirCallExpr {
            target: HirCallTarget::VectorBuiltin {
                shape: VectorShape::new(VectorElem::F32, 4),
                op: VectorOp::Store,
            },
            args: Vec::new(),
            callee_span: Span::dummy(),
            effect: CallEffect::default(),
        }));
        let body = HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Expression(store), Span::dummy())],
            Span::dummy(),
        );
        assert_eq!(
            decide_no_induction(Some(VectorizeHint::Disable), &body, HirTripCount::Unknown),
            LoopUnrollDirective::Source(VectorizeHint::Disable),
        );
    }
}
