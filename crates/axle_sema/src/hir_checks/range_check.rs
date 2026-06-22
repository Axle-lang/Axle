//! Reject `for-of` / `for-in` over non-`Range<T>` iterables.
//!
//! Standalone `a..b` / `a..=b` expressions lower to a
//! `{ T start, T end, i1 inclusive }` struct value via
//! `axle_codegen::hir_codegen::stubs::range_binary`. The remaining
//! sema-time check here is the for-of iterable shape.
//!
//! `for x of items` where `items` is **not** a `Range<T>` still
//! requires the iterator protocol. Until that ships, we reject at
//! sema time so the user gets a pointed diagnostic with the
//! iterable's span instead of a spanless `CodegenError::Unsupported`.

use crate::error::SemanticError;
use crate::pretty::pretty_type;
use axle_hir::visitor::{walk_hir_block, walk_hir_stmt, HirVisit};
use axle_hir::{HirBlock, HirExpr, HirProgram, HirStmt, HirStmtKind, HirType};

pub(crate) fn check(program: &HirProgram, errors: &mut Vec<SemanticError>) {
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
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        match &stmt.kind {
            HirStmtKind::ForOf(s) => {
                self.check_for_of_iterable(&s.iterable);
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
    /// Reject `for x of <expr>` when `<expr>`'s HIR type is not
    /// `Range<T>`. Until iterator-protocol lowering ships, only
    /// `for x of (lo..hi)` and `for x of <range-typed binding>` are
    /// supported.
    ///
    /// When the iterable *is* a `Range<T>`, the element `T` must be an
    /// integer: the induction steps by 1 and is carried in an integer
    /// register, so a floating-point range (`0.0..2.0`) has no valid
    /// lowering. Rejecting here turns what would be a codegen
    /// `into_int_value` panic into a pointed `E0518` diagnostic.
    fn check_for_of_iterable(&mut self, iter: &HirExpr) {
        match &iter.ty {
            HirType::Range(elem) if !elem.is_integer() => {
                self.errors
                    .push(SemanticError::for_of_range_must_be_integer(
                        &pretty_type(self.types, elem),
                        iter.span,
                    ));
            }
            HirType::Range(_) => {}
            _ => {
                self.errors.push(SemanticError::for_of_non_range_iterable(
                    &pretty_type(self.types, &iter.ty),
                    iter.span,
                ));
            }
        }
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
            body: HirBlock::new(
                vec![HirStmt::new(
                    HirStmtKind::ForOf(HirForOfStmt {
                        pattern: HirForPattern::Identifier(LocalId::new(0)),
                        iterable,
                        body: HirBlock::new(vec![], sp()),
                        vectorize_hint: None,
                        arena_per_iteration: false,
                        unroll_directive: axle_hir::LoopUnrollDirective::Inherit,
                        has_outer_continue: false,
                    }),
                    sp(),
                )],
                sp(),
            ),
            span: sp(),
            ..Default::default()
        };
        let mut p = HirProgram::new();
        p.push_function(f);
        p
    }

    /// `for x of 42` (i.e. iterable is not `Range<T>`) fires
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

    /// A `for-of` whose inner body holds another `for-of` over a
    /// non-`Range` iterable must still be reached by the walker — the
    /// inner non-range iterable fires its diagnostic. Pins that the
    /// `visit_block(&s.body)` descent in `visit_stmt` recurses into
    /// nested loops.
    #[test]
    fn for_of_nested_inside_loop_is_checked() {
        let inner_iter = HirExpr::new(
            HirNodeId::new(1),
            sp(),
            HirType::I32,
            HirExprKind::IntLiteral(0),
        );
        let inner = HirStmt::new(
            HirStmtKind::ForOf(HirForOfStmt {
                pattern: HirForPattern::Identifier(LocalId::new(1)),
                iterable: inner_iter,
                body: HirBlock::new(vec![], sp()),
                vectorize_hint: None,
                arena_per_iteration: false,
                unroll_directive: axle_hir::LoopUnrollDirective::Inherit,
                has_outer_continue: false,
            }),
            sp(),
        );
        let outer_iter = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::Range(Box::new(HirType::I32)),
            HirExprKind::IntLiteral(0),
        );
        let outer = HirFunction {
            id: FunctionId::new(0),
            name: "f".into(),
            kind: HirFunctionKind::Free,
            body: HirBlock::new(
                vec![HirStmt::new(
                    HirStmtKind::ForOf(HirForOfStmt {
                        pattern: HirForPattern::Identifier(LocalId::new(0)),
                        iterable: outer_iter,
                        body: HirBlock::new(vec![inner], sp()),
                        vectorize_hint: None,
                        arena_per_iteration: false,
                        unroll_directive: axle_hir::LoopUnrollDirective::Inherit,
                        has_outer_continue: false,
                    }),
                    sp(),
                )],
                sp(),
            ),
            span: sp(),
            ..Default::default()
        };
        let mut p = HirProgram::new();
        p.push_function(outer);
        let mut errors = Vec::new();
        check(&p, &mut errors);
        assert!(
            errors
                .iter()
                .any(|e| e.message.contains("requires a `Range<T>` iterable")),
            "nested for-of over a non-range iterable must be flagged, got {:?}",
            errors
        );
    }

    /// A `for x of 0..10` iterable is `Range<I32>` — sema must stay
    /// silent.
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

    /// `for x of 0.0..2.0` iterable is `Range<F64>` — the induction
    /// cannot step in an integer register, so sema must reject it with
    /// `for_of_range_must_be_integer` (E0518) carrying the iterable's
    /// span, rather than letting codegen panic on `into_int_value`.
    #[test]
    fn for_of_float_range_element_is_flagged() {
        let p = for_of_with_iterable_ty(HirType::Range(Box::new(HirType::F64)));
        let mut errors = Vec::new();
        check(&p, &mut errors);
        assert!(
            errors
                .iter()
                .any(|e| e.message.contains("requires an integer element type")),
            "expected for_of_range_must_be_integer diagnostic, got {:?}",
            errors
        );
    }
}
