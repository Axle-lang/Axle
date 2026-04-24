//! Reject standalone `a..b` / `a..=b` expressions.
//!
//! Audit §3.6 / BUG-CG-31. `HirExprKind::RangeBinary` only has a
//! real lowering when it appears as the `iterable` of a
//! [`HirForOfStmt`] / [`HirForInStmt`] (see
//! `axle_codegen::hir_codegen::loops::for_of_range`). In every other
//! position codegen returns `CodegenError::Unsupported` from
//! `pending::range_binary` — a message without a span.
//!
//! This pass walks the finished HIR once, skipping the iterable of
//! every for-of / for-in, and emits [`SemanticError::range_outside_for_of`]
//! for any `RangeBinary` that survives the filter. Users get a
//! pointed diagnostic at sema time instead of a generic
//! `Unsupported` at codegen time.
//!
//! Runs late in `build_with_ctx` — after escape + ownership +
//! exception + flow + type checks, since those don't look inside
//! ranges and we want range misuse to surface even when earlier
//! passes also flagged issues elsewhere.

use crate::error::SemanticError;
use axle_hir::visitor::{walk_hir_block, walk_hir_expr, walk_hir_stmt, HirVisit};
use axle_hir::{HirBlock, HirExpr, HirExprKind, HirProgram, HirStmt, HirStmtKind};

pub fn check(program: &HirProgram, errors: &mut Vec<SemanticError>) {
    let mut v = RangeChecker { errors };
    v.visit_program(program);
}

struct RangeChecker<'a> {
    errors: &'a mut Vec<SemanticError>,
}

impl<'a> HirVisit for RangeChecker<'a> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if matches!(&expr.kind, HirExprKind::RangeBinary(_)) {
            self.errors
                .push(SemanticError::range_outside_for_of(expr.span));
        }
        walk_hir_expr(self, expr);
    }

    fn visit_stmt(&mut self, stmt: &HirStmt) {
        match &stmt.kind {
            HirStmtKind::ForOf(s) => {
                // Skip the iterable — a RangeBinary there is fine.
                self.visit_for_pattern(&s.pattern);
                self.visit_iterable_skip_range(&s.iterable);
                self.visit_block(&s.body);
            }
            HirStmtKind::ForIn(s) => {
                self.visit_for_pattern(&s.pattern);
                self.visit_iterable_skip_range(&s.iterable);
                self.visit_block(&s.body);
            }
            _ => walk_hir_stmt(self, stmt),
        }
    }

    fn visit_block(&mut self, block: &HirBlock) {
        walk_hir_block(self, block);
    }
}

impl<'a> RangeChecker<'a> {
    /// Walk the iterable expression, but if it's itself a bare
    /// `RangeBinary`, descend into its children without flagging the
    /// outer node. A `for x of (1..(y..z))` nested range would still
    /// flag the inner one.
    fn visit_iterable_skip_range(&mut self, iter: &HirExpr) {
        match &iter.kind {
            HirExprKind::RangeBinary(r) => {
                walk_hir_expr(self, &r.lo);
                walk_hir_expr(self, &r.hi);
            }
            _ => walk_hir_expr(self, iter),
        }
    }

    fn visit_for_pattern(&mut self, _p: &axle_hir::HirForPattern) {
        // No sub-expressions in for-pattern today.
    }
}
