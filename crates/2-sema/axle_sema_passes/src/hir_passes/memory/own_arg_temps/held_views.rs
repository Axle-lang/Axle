//! The handles a name's value is read through, held for as long as the name.
//!
//! `let l = h.node.leaf` gives `l` an object the count of `h.node` keeps alive. A store
//! into `h.node` gives that count back while `l` is still read:
//!
//! ```text
//! let l = h.node.leaf;              let t = h.node;        one count more
//! h.node = share new Node(2);  ──►  let l = t.leaf;
//! read(l.v);                        h.node = share new Node(2);
//!                                   read(l.v);             given back after the last read
//! ```
//!
//! Which way it errs: a name the function hands out keeps its view as it was written.
//! The exit cannot give back the count of an object the caller goes on reading, so
//! holding it there would leak it at each call.
//!
//! Entry: a body, before its rewrite. Exit: the handles to name ahead of each `let`.

use std::collections::HashSet;

use axle_hir_core::ids::LocalId;

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::HirFunction;
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};
use axle_hir::visitor::{
    walk_hir_block, walk_hir_expr, walk_hir_function, walk_hir_stmt, HirVisit,
};

use super::Binder;

/// What a body does with the names it gives to views.
#[derive(Default)]
pub(super) struct ViewingBody {
    /// Whether running the body may release an object some place holds.
    releases: bool,
    /// The names a value the function hands out may come from.
    handed_out: HashSet<LocalId>,
    /// The counted handles the body stores over.
    rewritten: HashSet<LocalId>,
}

impl ViewingBody {
    /// Read `function`, whose run `releases` an object some place holds or does not.
    pub(super) fn of(function: &HirFunction, releases: bool) -> Self {
        let mut body = Self {
            releases,
            ..Default::default()
        };
        if releases {
            walk_hir_function(&mut body, function);
        }
        body
    }

    /// Whether a view may outlive the count of `handle`, a handle it is read through:
    /// it stands in a place, or in a name the body stores over.
    fn may_lose(&self, handle: &HirExpr) -> bool {
        handle.place_step().is_some()
            || handle
                .reads_local()
                .is_some_and(|name| self.rewritten.contains(&name))
    }

    fn note_handed_out(&mut self, value: &HirExpr) {
        if value.ty.is_primitive_or_void() {
            return;
        }
        let mut names = NamesRead::default();
        names.visit_expr(value);
        self.handed_out.extend(names.locals);
    }
}

impl HirVisit for ViewingBody {
    fn visit_block(&mut self, block: &HirBlock) {
        if let Some(value) = &block.result {
            self.note_handed_out(value);
        }
        walk_hir_block(self, block);
    }

    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::Return(Some(value)) = &stmt.kind {
            self.note_handed_out(value);
        }
        walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Assign(store) = &expr.kind {
            self.rewritten.extend(store.target.as_local());
        }
        walk_hir_expr(self, expr);
    }
}

/// Every local an expression reads.
#[derive(Default)]
struct NamesRead {
    locals: HashSet<LocalId>,
}

impl HirVisit for NamesRead {
    fn visit_expr(&mut self, expr: &HirExpr) {
        self.locals.extend(expr.reads_local());
        walk_hir_expr(self, expr);
    }
}

impl Binder<'_> {
    /// Name the handle the value of a `let` is read through, when the body may release
    /// it while the name lives.
    pub(super) fn hold_viewed(&mut self, stmt: &mut HirStmt) -> Vec<HirStmt> {
        let HirStmtKind::VariableDecl(decl) = &mut stmt.kind else {
            return Vec::new();
        };
        let body = self.viewing;
        if !body.releases || body.handed_out.contains(&decl.local) {
            return Vec::new();
        }
        // A number is copied, and a handle given to a name takes a count of its own.
        let view = decl
            .init
            .as_mut()
            .filter(|value| !value.ty.is_primitive_or_void() && !value.ty.is_strong_refcounted());
        let handle = view.and_then(HirExpr::handle_read_through_mut);
        match handle.filter(|handle| body.may_lose(handle)) {
            Some(handle) => self.name_owed(handle),
            None => Vec::new(),
        }
    }
}

#[cfg(test)]
#[path = "held_views_tests.rs"]
mod tests;
