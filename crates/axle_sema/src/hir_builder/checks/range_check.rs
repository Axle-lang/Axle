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

pub(in crate::hir_builder) fn check(program: &HirProgram, errors: &mut Vec<SemanticError>) {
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
            HirStmtKind::ForIn(s) => {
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
    fn check_for_of_iterable(&mut self, iter: &HirExpr) {
        if !matches!(&iter.ty, HirType::Range(_)) {
            self.errors.push(SemanticError::for_of_non_range_iterable(
                &pretty_type(self.types, &iter.ty),
                iter.span,
            ));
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
            params: vec![],
            return_type: HirType::Unit,
            body: HirBlock::new(
                vec![HirStmt::new(
                    HirStmtKind::ForOf(HirForOfStmt {
                        pattern: HirForPattern::Identifier(LocalId::new(0)),
                        iterable,
                        body: HirBlock::new(vec![], sp()),
                        vectorize_hint: None,
                        has_outer_continue: false,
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
            fp_mode: axle_hir::FpMode::default(),
            may_throw: false,
            uses_arena: false,
            ctor_inits_all: false,
            effective_return_type: HirType::Unit,
            inline_hint: axle_hir::InlineHint::default(),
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
}
