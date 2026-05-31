//! Stamp `unroll_directive: LoopUnrollDirective` on every loop
//! statement (for-of, for-in, for-loop, while, do-while). Combines
//! the source-level `@vectorize(...)` annotation with the heuristic
//! detectors so codegen reads a single stamped directive per loop.
//!
//! Decision priority:
//!
//!   1. Source-level `@vectorize` (always wins).
//!   2. for-of/for-in: small `0..K` trip count + heavy inner loop
//!      → `Disable`.
//!   3. for-of with `Identifier` pattern + non-affine indexed read
//!      → `Boost(8)`.
//!   4. while/do-while/for: strided-scatter shape → `Scatter`.
//!   5. Default → `Inherit`.

mod nested;
mod random_access;
mod small_unroll;
mod strided;

use axle_hir::visitor::{walk_hir_stmt_mut, HirVisitMut};
use axle_hir::LoopUnrollDirective;
use axle_hir::{HirBlock, HirExpr, HirForPattern, HirProgram, HirStmt, HirStmtKind};
use std::num::NonZeroU32;

/// Walk every function body and stamp `unroll_directive` on each
/// loop statement.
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
                w.unroll_directive = decide_no_induction(w.vectorize_hint, &w.body);
            }
            HirStmtKind::DoWhile(dw) => {
                dw.unroll_directive = decide_no_induction(dw.vectorize_hint, &dw.body);
            }
            HirStmtKind::ForLoop(fl) => {
                // C-style for loops take `fl.vectorize_hint` directly;
                // the strided-scatter detector does not run here.
                fl.unroll_directive = match fl.vectorize_hint {
                    Some(h) => LoopUnrollDirective::Source(h),
                    None => LoopUnrollDirective::Inherit,
                };
            }
            HirStmtKind::ForOf(fo) => {
                let induction = match &fo.pattern {
                    HirForPattern::Identifier(id) => Some(*id),
                    _ => None,
                };
                fo.unroll_directive =
                    decide_for_with_induction(fo.vectorize_hint, &fo.iterable, &fo.body, induction);
            }
            HirStmtKind::ForIn(fi) => {
                let induction = match &fi.pattern {
                    HirForPattern::Identifier(id) => Some(*id),
                    _ => None,
                };
                fi.unroll_directive =
                    decide_for_with_induction(fi.vectorize_hint, &fi.iterable, &fi.body, induction);
            }
            _ => {}
        }
        // Descend via the canonical walk: loop bodies, branch arms, and
        // any block-expression tails (where a nested loop the previous
        // hand-rolled walk could miss now still gets stamped).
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

/// Decision for `for-of` / `for-in`: the source hint always wins; if
/// absent, the (small-trip + nested) combo disables unroll; else a
/// non-affine indexed read with a known induction local boosts
/// unroll; else default.
fn decide_for_with_induction(
    source: Option<axle_common::VectorizeHint>,
    iterable: &HirExpr,
    body: &HirBlock,
    induction: Option<axle_hir::LocalId>,
) -> LoopUnrollDirective {
    if let Some(h) = source {
        return LoopUnrollDirective::Source(h);
    }
    if small_unroll::small_const_zero_to_n(iterable).is_some()
        && nested::contains_heavy_inner_loop(body)
    {
        return LoopUnrollDirective::Disable;
    }
    if let Some(ind) = induction {
        if random_access::has_non_affine_indexed_read(body, ind) {
            // SAFETY: 8 is a non-zero literal.
            return LoopUnrollDirective::Boost(NonZeroU32::new(8).expect("8 is non-zero"));
        }
    }
    LoopUnrollDirective::Inherit
}
