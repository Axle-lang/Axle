//! Reject standalone `a..b` / `a..=b` expressions and `for-of`
//! over non-`Range<T>` iterables.
//!
//! `HirExprKind::RangeBinary` only has a real lowering when it
//! appears as the `iterable` of a [`HirForOfStmt`] / [`HirForInStmt`]
//! (see `axle_codegen::hir_codegen::loops::for_of_range`). In every
//! other position codegen would fail with `Unsupported`.
//!
//! Symmetrically, `for x of items` where `items` is **not** a
//! `Range<T>` requires the iterator protocol, which hasn't shipped
//! (Wave 5 of the audit). Until then we reject those at sema time
//! so the user gets a pointed diagnostic with the iterable's span
//! instead of a spanless `CodegenError::Unsupported`.

use crate::error::SemanticError;
use crate::pretty::pretty_type;
use axle_hir::visitor::{walk_hir_block, walk_hir_expr, walk_hir_stmt, HirVisit};
use axle_hir::{HirBlock, HirExpr, HirExprKind, HirProgram, HirStmt, HirStmtKind, HirType};

pub fn check(program: &HirProgram, errors: &mut Vec<SemanticError>) {
    let mut v = RangeChecker {
        errors,
        types: &program.types,
    };
    v.visit_program(program);
}

struct RangeChecker<'a> {
    errors: &'a mut Vec<SemanticError>,
    types: &'a [(axle_hir::TypeId, axle_hir::HirTypeDef)],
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
                self.check_for_of_iterable(&s.iterable);
                self.visit_iterable_skip_range(&s.iterable);
                self.visit_block(&s.body);
            }
            HirStmtKind::ForIn(s) => {
                self.visit_for_pattern(&s.pattern);
                self.check_for_of_iterable(&s.iterable);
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

    /// Reject `for x of <expr>` when `<expr>`'s HIR type is not
    /// `Range<T>`. Iterator-protocol lowering is Wave 5 of the
    /// audit; until it ships, only `for x of (lo..hi)` is supported.
    fn check_for_of_iterable(&mut self, iter: &HirExpr) {
        if !matches!(&iter.ty, HirType::Range(_)) {
            self.errors.push(SemanticError::for_of_non_range_iterable(
                &pretty_type(self.types, &iter.ty),
                iter.span,
            ));
        }
    }

    fn visit_for_pattern(&mut self, _p: &axle_hir::HirForPattern) {
        // No sub-expressions in for-pattern today.
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_diagnostics::Span;
    use axle_hir::{
        FunctionId, HirBlock, HirExpr, HirExprKind, HirForOfStmt, HirForPattern, HirFunction,
        HirFunctionKind, HirNodeId, HirStmt, HirStmtKind, LocalId,
    };

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn for_of_with_iterable_ty(ty: HirType) -> HirProgram {
        let iterable = HirExpr::new(HirNodeId::new(0), sp(), ty, HirExprKind::IntLiteral(0));
        let f = HirFunction {
            id: FunctionId::new(0),
            name: "f".into(),
            kind: HirFunctionKind::Free,
            params: vec![],
            return_type: HirType::Unit,
            body: HirBlock::new(
                vec![HirStmt::new(
                    HirStmtKind::ForOf(HirForOfStmt {
                        pattern: HirForPattern::Identifier(LocalId::new(0)),
                        iterable,
                        body: HirBlock::new(vec![], sp()),
                    }),
                    sp(),
                )],
                sp(),
            ),
            throws: vec![],
            is_async: false,
            is_native: false,
            locals: vec![],
            span: sp(),
        };
        let mut p = HirProgram::new();
        p.push_function(f);
        p
    }

    /// W1.3: `for x of 42` (i.e. iterable is not `Range<T>`) fires
    /// `for_of_non_range_iterable` with the iterable's span.
    #[test]
    fn for_of_non_range_iterable_is_flagged() {
        let p = for_of_with_iterable_ty(HirType::I32);
        let mut errors = Vec::new();
        check(&p, &mut errors);
        assert!(
            errors
                .iter()
                .any(|e| e.message.contains("requires a `Range<T>` iterable")),
            "expected for_of_non_range_iterable diagnostic, got {:?}",
            errors
        );
    }

    /// W1.3: a `for x of 0..10` iterable is `Range<I32>` — sema
    /// must stay silent.
    #[test]
    fn for_of_range_iterable_is_silent() {
        let p = for_of_with_iterable_ty(HirType::Range(Box::new(HirType::I32)));
        let mut errors = Vec::new();
        check(&p, &mut errors);
        assert!(
            errors.is_empty(),
            "Range<I32> iterable must be accepted, got {:?}",
            errors
        );
    }
}
