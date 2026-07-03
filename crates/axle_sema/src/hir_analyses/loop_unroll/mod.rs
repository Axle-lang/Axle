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
//!   3. for-of with `Identifier` pattern + non-affine indexed read
//!      → `Boost(RANDOM_ACCESS_UNROLL_FACTOR)`.
//!   4. while/do-while/for: strided-scatter shape → `Scatter`.
//!   5. Default → `Inherit`.

mod nested;
mod random_access;
mod small_unroll;
mod strided;

use axle_common::limits::RANDOM_ACCESS_UNROLL_FACTOR;
use axle_hir::visitor::{walk_hir_stmt_mut, HirVisitMut};
use axle_hir::LoopUnrollDirective;
use axle_hir::{HirBlock, HirExpr, HirForPattern, HirProgram, HirStmt, HirStmtKind};
use std::num::NonZeroU32;

/// Walk every function body and stamp `meta.unroll_directive` on
/// each loop statement.
pub(crate) fn run(program: &mut HirProgram) {
    let mut annotator = LoopAnnotator;
    for f in program.functions.iter_mut() {
        annotator.visit_block(&mut f.body);
    }
}

struct LoopAnnotator;

impl HirVisitMut for LoopAnnotator {
    fn visit_stmt(&mut self, stmt: &mut HirStmt) {
        match &mut stmt.kind {
            HirStmtKind::While(w) => {
                w.meta.unroll_directive = decide_no_induction(w.meta.vectorize_hint, &w.body);
            }
            HirStmtKind::DoWhile(dw) => {
                dw.meta.unroll_directive = decide_no_induction(dw.meta.vectorize_hint, &dw.body);
            }
            HirStmtKind::ForLoop(fl) => {
                // C-style for loops take the source hint directly;
                // the strided-scatter detector does not run here.
                fl.meta.unroll_directive = match fl.meta.vectorize_hint {
                    Some(h) => LoopUnrollDirective::Source(h),
                    None => LoopUnrollDirective::Inherit,
                };
            }
            HirStmtKind::ForOf(fo) => {
                let induction = match &fo.pattern {
                    HirForPattern::Identifier(id) => Some(*id),
                    _ => None,
                };
                fo.meta.unroll_directive = decide_for_with_induction(
                    fo.meta.vectorize_hint,
                    &fo.iterable,
                    &fo.body,
                    induction,
                );
            }
            _ => {}
        }
        // Canonical descent stamps every nested loop — loop bodies,
        // branch arms, and loops in block-expression tail positions.
        walk_hir_stmt_mut(self, stmt);
    }
}

/// Decision for `while` / `do-while` / `for`: no induction-local
/// available, so the random-access / small-unroll combo never
/// triggers. Strided-scatter still applies.
fn decide_no_induction(
    source: Option<axle_common::VectorizeHint>,
    body: &HirBlock,
) -> LoopUnrollDirective {
    if let Some(h) = source {
        return LoopUnrollDirective::Source(h);
    }
    if strided::is_strided_scatter(body) {
        return LoopUnrollDirective::Scatter;
    }
    LoopUnrollDirective::Inherit
}

/// Decision for `for-of`: the source hint always wins; if absent, the
/// (small-trip + nested) combo disables unroll; else a non-affine
/// indexed read with a known induction local boosts unroll; else
/// default.
fn decide_for_with_induction(
    source: Option<axle_common::VectorizeHint>,
    iterable: &HirExpr,
    body: &HirBlock,
    induction: Option<axle_hir::LocalId>,
) -> LoopUnrollDirective {
    if let Some(h) = source {
        return LoopUnrollDirective::Source(h);
    }
    if small_unroll::is_small_const_zero_to_n(iterable) && nested::contains_heavy_inner_loop(body) {
        return LoopUnrollDirective::Disable;
    }
    if let Some(ind) = induction {
        if random_access::has_non_affine_indexed_read(body, ind) {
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
    use super::*;
    use axle_common::VectorizeHint;
    use axle_diagnostics::Span;
    use axle_hir::{
        BoundsCheckPolicy, HirIndexExpr, HirNodeId, HirRangeBinary, HirType, IndexSignedness,
        LocalId, RangeSignedness,
    };

    fn expr(kind: axle_hir::HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::dummy(), HirType::I64, kind)
    }

    fn local(id: u32) -> HirExpr {
        expr(axle_hir::HirExprKind::Local(LocalId::new(id)))
    }

    fn empty_body() -> HirBlock {
        HirBlock::new(vec![], Span::dummy())
    }

    /// A body holding `arr[v]` with `v != induction` — drives the
    /// random-access boost when no source hint is present.
    fn random_access_body() -> HirBlock {
        let read = expr(axle_hir::HirExprKind::Index(HirIndexExpr {
            receiver: Box::new(local(2)),
            idx: Box::new(local(1)),
            idx_signedness: IndexSignedness::Signed,
            check: BoundsCheckPolicy::Checked,
        }));
        HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Expression(read), Span::dummy())],
            Span::dummy(),
        )
    }

    fn range_0_to(n: i64) -> HirExpr {
        expr(axle_hir::HirExprKind::RangeBinary(HirRangeBinary {
            inclusive: false,
            lo: Box::new(expr(axle_hir::HirExprKind::IntLiteral(0))),
            hi: Box::new(expr(axle_hir::HirExprKind::IntLiteral(n))),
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
        );
        let factor =
            NonZeroU32::new(RANDOM_ACCESS_UNROLL_FACTOR).expect("factor is non-zero in test");
        assert_eq!(d, LoopUnrollDirective::Boost(factor));
    }

    #[test]
    fn test_decide_for_with_induction_plain_loop_inherits() {
        let d =
            decide_for_with_induction(None, &range_0_to(100), &empty_body(), Some(LocalId::new(0)));
        assert_eq!(d, LoopUnrollDirective::Inherit);
    }

    #[test]
    fn test_decide_no_induction_source_hint_wins() {
        let d = decide_no_induction(Some(VectorizeHint::Disable), &empty_body());
        assert_eq!(d, LoopUnrollDirective::Source(VectorizeHint::Disable));
    }

    #[test]
    fn test_decide_no_induction_plain_loop_inherits() {
        let d = decide_no_induction(None, &empty_body());
        assert_eq!(d, LoopUnrollDirective::Inherit);
    }
}
