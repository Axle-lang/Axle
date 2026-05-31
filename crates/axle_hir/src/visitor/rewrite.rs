//! Statement-list rewriting visitor — [`HirStmtRewrite`].
//!
//! `HirVisitMut` walks statements in place and cannot grow a block:
//! [`super::visit_mut::walk_hir_block_mut`] iterates `&mut block.stmts`
//! by reference, so a pass that must *insert a sibling* (a
//! `RefcountInc` before a `let`, a scope-exit `RefcountDec` before a
//! `return`) has no seam to do it. Those passes consume each
//! statement by value and push zero-or-more replacements into an
//! `out` vec.
//!
//! This trait factors the exhaustive block-descent skeleton those
//! rewriters share. The default [`walk_stmt_rewrite`] recurses into
//! every nested block via [`HirStmtRewrite::rewrite_block`] and then
//! re-emits the statement verbatim, matching on **every**
//! `HirStmtKind` (no wildcard) so a newly-added variant breaks the
//! build until its routing is decided.
//!
//! Descent set: the walker recurses into `If` (then / else / else-if),
//! `While`, `DoWhile`, `ForLoop`, `ForOf`, `ForIn`, `Switch`
//! (cases + default), `Block`, `TryCatch` (try + catches), and
//! `Synchronized`. `TryResources` and `Defer` are re-emitted without
//! descent — the statement-list rewriters that use this trait do not
//! insert into those bodies; a rewriter that needs to reach inside
//! overrides the relevant arm.

use crate::stmt::{HirBlock, HirStmt, HirStmtKind};

/// In-place statement-list rewriter. A pass implements only the
/// `rewrite_stmt` arms it cares about and delegates the rest to
/// [`walk_stmt_rewrite`] for exhaustive descent + verbatim re-emit.
pub trait HirStmtRewrite {
    /// Rewrite a block's statement list in place. Takes the `stmts`
    /// vec, feeds each through `rewrite_stmt`, and reinstalls the
    /// (possibly grown / shrunk) result. The trailing `block.result`
    /// expression is left untouched — it can never host a sibling
    /// statement.
    fn rewrite_block(&mut self, block: &mut HirBlock) {
        walk_block_rewrite(self, block);
    }

    /// Consume one statement and push its replacement(s) onto `out`.
    /// The default descends into nested blocks and re-emits the
    /// statement unchanged.
    fn rewrite_stmt(&mut self, stmt: HirStmt, out: &mut Vec<HirStmt>) {
        walk_stmt_rewrite(self, stmt, out);
    }
}

/// Default [`HirStmtRewrite::rewrite_block`] implementation.
pub fn walk_block_rewrite<V: HirStmtRewrite + ?Sized>(v: &mut V, block: &mut HirBlock) {
    let stmts = std::mem::take(&mut block.stmts);
    let mut out = Vec::with_capacity(stmts.len());
    for stmt in stmts {
        v.rewrite_stmt(stmt, &mut out);
    }
    block.stmts = out;
}

/// Default [`HirStmtRewrite::rewrite_stmt`] implementation: recurse
/// into nested blocks, then re-emit the statement verbatim.
pub fn walk_stmt_rewrite<V: HirStmtRewrite + ?Sized>(
    v: &mut V,
    mut stmt: HirStmt,
    out: &mut Vec<HirStmt>,
) {
    let span = stmt.span;
    match &mut stmt.kind {
        HirStmtKind::If(i) => {
            v.rewrite_block(&mut i.then_block);
            if let Some(b) = i.else_block.as_mut() {
                v.rewrite_block(b);
            }
            if let Some(else_if) = i.else_if.as_mut() {
                // The `else_if` slot holds exactly one statement, so it
                // cannot host a prepended sibling. Rewrite the inner
                // statement through a scratch vec and reinstall the
                // result. The slot is always an `If` (the `else if`
                // grammar), which the rewriters re-emit one-for-one, so
                // a single result is the invariant — assert it rather
                // than silently dropping any extra a future rewriter
                // might emit here.
                let inner =
                    std::mem::replace(else_if.as_mut(), HirStmt::new(HirStmtKind::Error, span));
                let mut scratch = Vec::new();
                v.rewrite_stmt(inner, &mut scratch);
                debug_assert!(
                    scratch.len() <= 1,
                    "else-if rewrite produced {} statements; the slot holds exactly one",
                    scratch.len()
                );
                if let Some(first) = scratch.into_iter().next() {
                    *else_if.as_mut() = first;
                }
            }
        }
        HirStmtKind::While(w) => v.rewrite_block(&mut w.body),
        HirStmtKind::DoWhile(dw) => v.rewrite_block(&mut dw.body),
        HirStmtKind::ForLoop(fl) => v.rewrite_block(&mut fl.body),
        HirStmtKind::ForOf(fo) => v.rewrite_block(&mut fo.body),
        HirStmtKind::ForIn(fi) => v.rewrite_block(&mut fi.body),
        HirStmtKind::Switch(sw) => {
            for case in &mut sw.cases {
                v.rewrite_block(&mut case.body);
            }
            if let Some(d) = sw.default.as_mut() {
                v.rewrite_block(d);
            }
        }
        HirStmtKind::Block(b) => v.rewrite_block(b),
        HirStmtKind::TryCatch(tc) => {
            v.rewrite_block(&mut tc.try_block);
            for c in &mut tc.catches {
                v.rewrite_block(&mut c.body);
            }
        }
        HirStmtKind::Synchronized(s) => v.rewrite_block(&mut s.body),

        // Re-emitted verbatim, no descent. Enumerated explicitly so a
        // new `HirStmtKind` forces a routing decision here rather than
        // being silently passed through a wildcard.
        HirStmtKind::VariableDecl(_)
        | HirStmtKind::Expression(_)
        | HirStmtKind::Return(_)
        | HirStmtKind::Break
        | HirStmtKind::Continue
        | HirStmtKind::Throw(_)
        | HirStmtKind::TryResources(_)
        | HirStmtKind::Defer(_)
        | HirStmtKind::Free(_)
        | HirStmtKind::FreeArray { .. }
        | HirStmtKind::StringFree(_)
        | HirStmtKind::MutexDestroy(_)
        | HirStmtKind::StackDtor { .. }
        | HirStmtKind::SuperCall(_)
        | HirStmtKind::Unset(_)
        | HirStmtKind::ArrayFill(_)
        | HirStmtKind::ArrayCopy(_)
        | HirStmtKind::NestedItem(_)
        | HirStmtKind::Error => {}
    }
    out.push(stmt);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::expr::{HirExpr, HirExprKind};
    use crate::ids::HirNodeId;
    use crate::stmt::{HirIfStmt, HirWhileStmt, LoopUnrollDirective};
    use crate::ty::HirType;
    use axle_diagnostics::Span;

    fn expr_stmt(id: u32) -> HirStmt {
        let e = HirExpr::new(
            HirNodeId::new(id),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(id as i64),
        );
        HirStmt::new(HirStmtKind::Expression(e), Span::dummy())
    }

    fn block(stmts: Vec<HirStmt>) -> HirBlock {
        HirBlock::new(stmts, Span::dummy())
    }

    /// Prepends a marker `Expression(IntLiteral(999))` before every
    /// statement carrying `IntLiteral(7)` — exercises sibling
    /// insertion and exhaustive descent into nested blocks.
    struct Marker;
    impl HirStmtRewrite for Marker {
        fn rewrite_stmt(&mut self, stmt: HirStmt, out: &mut Vec<HirStmt>) {
            if let HirStmtKind::Expression(e) = &stmt.kind {
                if matches!(e.kind, HirExprKind::IntLiteral(7)) {
                    out.push(expr_stmt(999));
                }
            }
            walk_stmt_rewrite(self, stmt, out);
        }
    }

    fn lit_values(b: &HirBlock) -> Vec<i64> {
        b.stmts
            .iter()
            .filter_map(|s| match &s.kind {
                HirStmtKind::Expression(e) => match e.kind {
                    HirExprKind::IntLiteral(v) => Some(v),
                    _ => None,
                },
                _ => None,
            })
            .collect()
    }

    #[test]
    fn inserts_sibling_before_match_at_top_level() {
        let mut b = block(vec![expr_stmt(1), expr_stmt(7), expr_stmt(2)]);
        Marker.rewrite_block(&mut b);
        // 999 prepended immediately before the 7.
        assert_eq!(lit_values(&b), vec![1, 999, 7, 2]);
    }

    #[test]
    fn descends_into_nested_loop_body() {
        let inner = block(vec![expr_stmt(7)]);
        let while_stmt = HirStmt::new(
            HirStmtKind::While(HirWhileStmt {
                condition: HirExpr::new(
                    HirNodeId::new(100),
                    Span::dummy(),
                    HirType::Bool,
                    HirExprKind::BoolLiteral(true),
                ),
                body: inner,
                vectorize_hint: None,
                arena_per_iteration: false,
                unroll_directive: LoopUnrollDirective::Inherit,
            }),
            Span::dummy(),
        );
        let mut b = block(vec![while_stmt]);
        Marker.rewrite_block(&mut b);
        let HirStmtKind::While(w) = &b.stmts[0].kind else {
            panic!("expected while");
        };
        assert_eq!(lit_values(&w.body), vec![999, 7]);
    }

    #[test]
    fn does_not_descend_into_defer() {
        // A `defer { 7 }` must NOT receive the marker — the rewriter
        // re-emits Defer without descent (historical behaviour).
        let deferred = HirStmt::new(HirStmtKind::Block(block(vec![expr_stmt(7)])), Span::dummy());
        let defer_stmt = HirStmt::new(HirStmtKind::Defer(Box::new(deferred)), Span::dummy());
        let mut b = block(vec![defer_stmt]);
        Marker.rewrite_block(&mut b);
        // Still exactly one statement (the Defer); no 999 inserted.
        assert_eq!(b.stmts.len(), 1);
        assert!(matches!(b.stmts[0].kind, HirStmtKind::Defer(_)));
    }

    #[test]
    fn descends_through_else_if_chain() {
        let else_if = HirStmt::new(
            HirStmtKind::If(HirIfStmt {
                condition: HirExpr::new(
                    HirNodeId::new(200),
                    Span::dummy(),
                    HirType::Bool,
                    HirExprKind::BoolLiteral(true),
                ),
                then_block: block(vec![expr_stmt(7)]),
                else_block: None,
                else_if: None,
            }),
            Span::dummy(),
        );
        let outer = HirStmt::new(
            HirStmtKind::If(HirIfStmt {
                condition: HirExpr::new(
                    HirNodeId::new(201),
                    Span::dummy(),
                    HirType::Bool,
                    HirExprKind::BoolLiteral(true),
                ),
                then_block: block(vec![]),
                else_block: None,
                else_if: Some(Box::new(else_if)),
            }),
            Span::dummy(),
        );
        let mut b = block(vec![outer]);
        Marker.rewrite_block(&mut b);
        let HirStmtKind::If(i) = &b.stmts[0].kind else {
            panic!("expected if");
        };
        let else_if = i.else_if.as_ref().expect("else_if preserved");
        let HirStmtKind::If(inner) = &else_if.kind else {
            panic!("expected else-if to stay an If");
        };
        assert_eq!(lit_values(&inner.then_block), vec![999, 7]);
    }
}
