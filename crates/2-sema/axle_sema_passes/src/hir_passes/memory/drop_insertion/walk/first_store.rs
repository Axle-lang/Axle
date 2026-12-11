//! A binding declared without a value takes the value of its first store as
//! its initialiser.
//!
//! Every provenance question `drop_insertion` asks is asked of a
//! **declaration's** initialiser: what the binding reaches, whether this body
//! acquired it, whether a later store supersedes a value it uniquely owns. A
//! `let a : T[];` answers none of them, so the allocation stored into it a line
//! later was acquired by nobody and released by nobody.
//!
//! Rewriting `let a : T[]; …; a = v;` to `…; let a : T[] = v;` gives each of
//! those questions the binding it was written for, instead of teaching each a
//! second spelling. The move changes nothing the program can observe: until
//! that store the slot holds no value, and no statement between the two
//! mentions the binding.
//!
//! A store inside a branch is not folded: the declaration starts at null and
//! the store itself files the release (`Walker::claim_store_release`).
//!
//! Entry: a body as lowering and the earlier passes left it. Exit: the same
//! body, where each declaration folded here carries its first store's value as
//! its initialiser and sits at that store's position.

use std::mem;

use axle_hir_core::ids::LocalId;

use axle_hir::expr::{CaptureSource, HirExpr, HirExprKind, HirLValue};
use axle_hir::stmt::{HirBlock, HirStmtKind};
use axle_hir::visitor;
use axle_hir::visitor::{walk_hir_block_mut, HirVisit, HirVisitMut};

/// Fold each value-less declaration in `body`, at every nesting depth, into the
/// store that first gives it a value.
pub(in super::super) fn fold_into_declarations(body: &mut HirBlock) {
    Folder.visit_block(body);
}

struct Folder;

impl HirVisitMut for Folder {
    fn visit_block(&mut self, block: &mut HirBlock) {
        fold_block(block);
        walk_hir_block_mut(self, block);
    }
}

/// Fold the declarations of one statement list. Nested lists are the walker's.
fn fold_block(block: &mut HirBlock) {
    let mut i = 0;
    while i < block.stmts.len() {
        let Some(store) = first_store_of(block, i) else {
            i += 1;
            continue;
        };
        let Some(value) = take_stored_value(block, store) else {
            i += 1;
            continue;
        };
        let mut decl = block.stmts.remove(i);
        if let HirStmtKind::VariableDecl(d) = &mut decl.kind {
            d.init = Some(value);
        }
        // The store sat after the declaration, so its index moved down by one.
        block.stmts[store - 1] = decl;
    }
}

/// The index of the statement that gives the value-less declaration at `decl`
/// its first value: the first statement after it mentioning the local, when
/// that statement is a plain `local = v` whose `v` reads nothing of the local.
///
/// Any other first mention — a read, a store through a place, an address, a
/// store inside a branch or a loop — declines, and so does a local only the
/// block's tail mentions.
fn first_store_of(block: &HirBlock, decl: usize) -> Option<usize> {
    let HirStmtKind::VariableDecl(d) = &block.stmts[decl].kind else {
        return None;
    };
    if d.init.is_some() {
        return None;
    }
    let local = d.local;
    let (index, stmt) = block
        .stmts
        .iter()
        .enumerate()
        .skip(decl + 1)
        .find(|(_, s)| mentions_local(local, |m| m.visit_stmt(s)))?;
    let HirStmtKind::Expression(e) = &stmt.kind else {
        return None;
    };
    let HirExprKind::Assign(assign) = &e.kind else {
        return None;
    };
    let stores_the_local = matches!(assign.target, HirLValue::Local(id) if id == local);
    let reads_the_local = mentions_local(local, |m| m.visit_expr(&assign.value));
    (stores_the_local && !reads_the_local).then_some(index)
}

/// Take the value out of the `local = v` statement at `store`, leaving an
/// error node behind in a statement the caller is about to overwrite.
fn take_stored_value(block: &mut HirBlock, store: usize) -> Option<HirExpr> {
    let HirStmtKind::Expression(e) = &mut block.stmts[store].kind else {
        return None;
    };
    let placeholder = HirExpr::new(e.id, e.span, e.ty.clone(), HirExprKind::Error);
    let HirExprKind::Assign(assign) = &mut e.kind else {
        return None;
    };
    Some(mem::replace(assign.value.as_mut(), placeholder))
}

/// `true` when anything `visit` reaches names `local` — a read, a store, an
/// address, a capture.
fn mentions_local(local: LocalId, visit: impl FnOnce(&mut Mentions)) -> bool {
    let mut m = Mentions {
        local,
        found: false,
    };
    visit(&mut m);
    m.found
}

struct Mentions {
    local: LocalId,
    found: bool,
}

impl HirVisit for Mentions {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if matches!(expr.kind, HirExprKind::Local(id) if id == self.local) {
            self.found = true;
        }
        visitor::walk_hir_expr(self, expr);
    }

    fn visit_lvalue(&mut self, lvalue: &HirLValue) {
        if matches!(lvalue, HirLValue::Local(id) if *id == self.local) {
            self.found = true;
        }
        visitor::walk_hir_lvalue(self, lvalue);
    }

    fn visit_capture_source(&mut self, source: &CaptureSource) {
        if matches!(source, CaptureSource::Local(id) if *id == self.local) {
            self.found = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_common::Mutability;
    use axle_diagnostics::Span;
    use axle_hir_core::ids::HirNodeId;
    use axle_hir_core::ty::HirType;

    use axle_hir::expr::HirAssignExpr;
    use axle_hir::stmt::{HirStmt, HirVariableDecl};

    use super::*;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn expr(kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), sp(), HirType::I64, kind)
    }

    fn a() -> LocalId {
        LocalId::new(0)
    }

    /// `let a : i64;`
    fn decl() -> HirStmt {
        HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: a(),
                name: "a".into(),
                ty: HirType::I64,
                init: None,
                mutability: Mutability::Mutable,
            }),
            sp(),
        )
    }

    /// `a = value;`
    fn store(value: HirExpr) -> HirStmt {
        let assign = expr(HirExprKind::Assign(HirAssignExpr {
            target: HirLValue::Local(a()),
            value: Box::new(value),
        }));
        HirStmt::new(HirStmtKind::Expression(assign), sp())
    }

    /// A statement that reads `a`.
    fn read() -> HirStmt {
        HirStmt::new(HirStmtKind::Expression(expr(HirExprKind::Local(a()))), sp())
    }

    /// A statement that names nothing.
    fn unrelated() -> HirStmt {
        HirStmt::new(
            HirStmtKind::Expression(expr(HirExprKind::IntLiteral(7))),
            sp(),
        )
    }

    fn folded(stmts: Vec<HirStmt>) -> HirBlock {
        let mut block = HirBlock::new(stmts, sp());
        fold_into_declarations(&mut block);
        block
    }

    /// Whether `stmt` is the declaration of `a` still carrying no value.
    fn is_value_less_decl(stmt: &HirStmt) -> bool {
        matches!(&stmt.kind, HirStmtKind::VariableDecl(d) if d.init.is_none())
    }

    #[test]
    fn test_fold_into_declarations_first_store_becomes_the_initialiser_at_its_position() {
        let block = folded(vec![
            decl(),
            unrelated(),
            store(expr(HirExprKind::IntLiteral(1))),
            read(),
        ]);
        assert_eq!(block.stmts.len(), 3, "the declaration replaces the store");
        assert!(
            matches!(
                &block.stmts[1].kind,
                HirStmtKind::VariableDecl(d)
                    if matches!(d.init.as_ref().map(|e| &e.kind), Some(HirExprKind::IntLiteral(1)))
            ),
            "the declaration sits where the store was and carries its value"
        );
    }

    /// A read ahead of the store sees a slot with no value, so moving the
    /// declaration past it would change what the program means.
    #[test]
    fn test_fold_into_declarations_read_before_the_store_declines() {
        let block = folded(vec![
            decl(),
            read(),
            store(expr(HirExprKind::IntLiteral(1))),
        ]);
        assert!(is_value_less_decl(&block.stmts[0]));
        assert_eq!(block.stmts.len(), 3);
    }

    /// `a = a` reads the binding it is about to become the initialiser of.
    #[test]
    fn test_fold_into_declarations_store_reading_the_local_declines() {
        let block = folded(vec![decl(), store(expr(HirExprKind::Local(a())))]);
        assert!(is_value_less_decl(&block.stmts[0]));
        assert_eq!(block.stmts.len(), 2);
    }

    /// A store inside a nested block may not run, so it is not the first value.
    #[test]
    fn test_fold_into_declarations_store_in_a_nested_block_declines() {
        let nested = HirBlock::new(vec![store(expr(HirExprKind::IntLiteral(1)))], sp());
        let block = folded(vec![decl(), HirStmt::new(HirStmtKind::Block(nested), sp())]);
        assert!(is_value_less_decl(&block.stmts[0]));
    }

    /// The fold reaches a declaration at any depth, not only in the body's own
    /// statement list.
    #[test]
    fn test_fold_into_declarations_folds_inside_a_nested_block() {
        let nested = HirBlock::new(vec![decl(), store(expr(HirExprKind::IntLiteral(1)))], sp());
        let block = folded(vec![HirStmt::new(HirStmtKind::Block(nested), sp())]);
        let HirStmtKind::Block(inner) = &block.stmts[0].kind else {
            panic!("the outer statement is still the nested block");
        };
        assert_eq!(inner.stmts.len(), 1);
        assert!(!is_value_less_decl(&inner.stmts[0]));
    }
}
