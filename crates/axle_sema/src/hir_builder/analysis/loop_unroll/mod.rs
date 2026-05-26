//! Stamp `unroll_directive: LoopUnrollDirective` on every loop
//! statement (for-of, for-in, for-loop, while, do-while). Combines
//! the source-level `@vectorize(...)` annotation with the heuristic
//! detectors lifted out of `axle_codegen::hir_codegen::loops::auto_hint`.
//!
//! Decision priority (mirrors the historic codegen `effective_hint`
//! computation):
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

use axle_hir::LoopUnrollDirective;
use axle_hir::{HirBlock, HirExpr, HirExprKind, HirForPattern, HirProgram, HirStmt, HirStmtKind};
use std::num::NonZeroU32;

/// Walk every function body and stamp `unroll_directive` on each
/// loop statement.
pub(in crate::hir_builder) fn run(program: &mut HirProgram) {
    for f in program.functions.iter_mut() {
        annotate_block(&mut f.body);
    }
}

fn annotate_block(block: &mut HirBlock) {
    for stmt in block.stmts.iter_mut() {
        annotate_stmt(stmt);
    }
    if let Some(tail) = block.result.as_deref_mut() {
        annotate_expr(tail);
    }
}

fn annotate_stmt(stmt: &mut HirStmt) {
    match &mut stmt.kind {
        HirStmtKind::While(w) => {
            w.unroll_directive = decide_no_induction(w.vectorize_hint, &w.body);
            annotate_block(&mut w.body);
        }
        HirStmtKind::DoWhile(dw) => {
            dw.unroll_directive = decide_no_induction(dw.vectorize_hint, &dw.body);
            annotate_block(&mut dw.body);
        }
        HirStmtKind::ForLoop(fl) => {
            // Historic codegen: `lower_for_loop` consumed
            // `fl.vectorize_hint` directly without running the
            // strided-scatter detector — match that here.
            fl.unroll_directive = match fl.vectorize_hint {
                Some(h) => LoopUnrollDirective::Source(h),
                None => LoopUnrollDirective::Inherit,
            };
            if let Some(init) = fl.init.as_deref_mut() {
                annotate_stmt(init);
            }
            annotate_block(&mut fl.body);
        }
        HirStmtKind::ForOf(fo) => {
            let induction = match &fo.pattern {
                HirForPattern::Identifier(id) => Some(*id),
                _ => None,
            };
            fo.unroll_directive =
                decide_for_with_induction(fo.vectorize_hint, &fo.iterable, &fo.body, induction);
            annotate_block(&mut fo.body);
        }
        HirStmtKind::ForIn(fi) => {
            let induction = match &fi.pattern {
                HirForPattern::Identifier(id) => Some(*id),
                _ => None,
            };
            fi.unroll_directive =
                decide_for_with_induction(fi.vectorize_hint, &fi.iterable, &fi.body, induction);
            annotate_block(&mut fi.body);
        }
        HirStmtKind::If(s) => {
            annotate_block(&mut s.then_block);
            if let Some(b) = s.else_block.as_mut() {
                annotate_block(b);
            }
            if let Some(elif) = s.else_if.as_deref_mut() {
                annotate_stmt(elif);
            }
        }
        HirStmtKind::Block(b) => annotate_block(b),
        HirStmtKind::Switch(s) => {
            for c in s.cases.iter_mut() {
                annotate_block(&mut c.body);
            }
            if let Some(d) = s.default.as_mut() {
                annotate_block(d);
            }
        }
        HirStmtKind::TryCatch(tc) => {
            annotate_block(&mut tc.try_block);
            for c in tc.catches.iter_mut() {
                annotate_block(&mut c.body);
            }
        }
        HirStmtKind::Synchronized(s) => annotate_block(&mut s.body),
        HirStmtKind::Defer(inner) => annotate_stmt(inner),
        HirStmtKind::Expression(e) | HirStmtKind::Return(Some(e)) => {
            annotate_expr(e);
        }
        HirStmtKind::Throw(t) => annotate_expr(&mut t.value),
        _ => {}
    }
}

fn annotate_expr(expr: &mut HirExpr) {
    match &mut expr.kind {
        HirExprKind::Block(b) | HirExprKind::AsyncBlock(b) => annotate_block(b),
        HirExprKind::If(c) | HirExprKind::Ternary(c) => {
            annotate_expr(&mut c.then_expr);
            annotate_expr(&mut c.else_expr);
        }
        HirExprKind::Match(m) => {
            for arm in m.arms.iter_mut() {
                annotate_expr(&mut arm.body);
                if let Some(g) = arm.guard.as_mut() {
                    annotate_expr(g);
                }
            }
        }
        _ => {}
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
