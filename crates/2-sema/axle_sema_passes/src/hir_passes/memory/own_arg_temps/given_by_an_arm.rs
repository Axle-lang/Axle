//! An arm that builds its value over several statements.
//!
//! ```text
//! let n = match c { 1 => new Node(1), _ => { let inner = new Node(2); inner; }, };
//!
//!   let n : Node;
//!   match c { 1 => { n = new Node(1); }, _ => { let inner = new Node(2); n = inner; }, }
//! ```
//!
//! Read closed, the block gives away an object no statement gives to `n`, and neither arm's
//! object is released. Opened, `n = inner` is a store like any other.
//!
//! An object the block gave away may have been left to the arena. `n` releases it as an
//! object of the heap, so it is built there, under whichever name of the block it was given
//! first (`let a = new Node(2); let b = a; b`).
//!
//! Entry: the block of an arm that gives an object or a buffer. Exit: the same statements,
//! and a store of what the block gave.

use std::collections::{HashMap, HashSet};

use axle_hir_core::ids::LocalId;

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};
use axle_hir::visitor::{
    walk_hir_expr, walk_hir_expr_mut, walk_hir_stmt, walk_hir_stmt_mut, HirVisit, HirVisitMut,
};

use axle_sema_kernel::dataflow;

use super::filled_in_place::build_on_the_heap;
use super::Binder;

impl Binder<'_> {
    /// `block`, with the value it gave stored into `receiver` at its end.
    pub(super) fn ending_with_a_store(
        &mut self,
        mut block: HirBlock,
        receiver: LocalId,
    ) -> HirBlock {
        if let Some(given) = block.result.take() {
            NamesGiven::by(&given, &block).visit_block(&mut block);
            block.stmts.push(self.store_into(receiver, *given));
        }
        block
    }
}

/// Builds on the heap what is put in a name the block gives.
struct NamesGiven {
    names: HashSet<LocalId>,
}

impl NamesGiven {
    /// The names `given` may read, and those copied into them by `block`.
    fn by(given: &HirExpr, block: &HirBlock) -> Self {
        let mut copies = Copies::default();
        copies.visit_block(block);
        let names = dataflow::propagate(given.local_leaves(), |name| {
            copies.sources.get(&name).cloned().unwrap_or_default()
        });
        Self { names }
    }
}

impl HirVisitMut for NamesGiven {
    fn visit_stmt(&mut self, stmt: &mut HirStmt) {
        if let HirStmtKind::VariableDecl(decl) = &mut stmt.kind {
            let init = decl.init.as_mut();
            if let Some(init) = init.filter(|_| self.names.contains(&decl.local)) {
                build_on_the_heap(init);
            }
        }
        walk_hir_stmt_mut(self, stmt);
    }

    fn visit_expr(&mut self, expr: &mut HirExpr) {
        if let HirExprKind::Assign(store) = &mut expr.kind {
            let name = store.target.as_local();
            if name.is_some_and(|name| self.names.contains(&name)) {
                build_on_the_heap(&mut store.value);
            }
        }
        walk_hir_expr_mut(self, expr);
    }
}

/// For each name, the names whose object it is given.
#[derive(Default)]
struct Copies {
    sources: HashMap<LocalId, HashSet<LocalId>>,
}

impl Copies {
    fn note(&mut self, name: LocalId, value: &HirExpr) {
        self.sources
            .entry(name)
            .or_default()
            .extend(value.local_leaves());
    }
}

impl HirVisit for Copies {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::VariableDecl(decl) = &stmt.kind {
            if let Some(init) = &decl.init {
                self.note(decl.local, init);
            }
        }
        walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        if let Some((name, value)) = expr.stored_into_local() {
            self.note(name, value);
        }
        walk_hir_expr(self, expr);
    }
}
