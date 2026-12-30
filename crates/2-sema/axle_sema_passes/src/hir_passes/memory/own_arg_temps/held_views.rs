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
//! A name declared earlier, or given one of several values, meets its handle on one path
//! or another. The handle's own name then waits at null where the view's name lives:
//!
//! ```text
//! var l = other;                    var t : Shared<Node> | null = null;
//!                                   var l = other;
//! if (c) { l = h.node.leaf; }  ──►  if (c) { l = { t = h.node; t }.leaf; }
//!
//! let l = c ? h.node.leaf : other;  let l = c ? { t = h.node; t }.leaf : other;
//! ```
//!
//! Which way it errs: a name the function hands out keeps its view as it was written.
//! The exit cannot give back the count of an object the caller goes on reading, so
//! holding it there would leak it at each call.
//!
//! Entry: a body, before its rewrite. Exit: the handles to name for each value a name is
//! given.

use std::collections::HashSet;

use axle_hir_core::ids::LocalId;

use axle_hir::expr::{HirExpr, HirExprKind, HirLValue};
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

/// Where the name a statement gives a value to was declared.
#[derive(Clone, Copy, PartialEq, Eq)]
enum NameDeclared {
    /// By this very statement.
    Here,
    /// Ahead of it: the name may outlive the block the statement stands in.
    Earlier,
}

/// A value a statement gives to a name.
struct Named<'s> {
    name: LocalId,
    declared: NameDeclared,
    value: &'s mut HirExpr,
}

impl<'s> Named<'s> {
    /// `let name = value;` or `name = value;`.
    fn by(stmt: &'s mut HirStmt) -> Option<Self> {
        let stored = match &mut stmt.kind {
            HirStmtKind::VariableDecl(decl) => {
                return Some(Named {
                    name: decl.local,
                    declared: NameDeclared::Here,
                    value: decl.init.as_mut()?,
                });
            }
            HirStmtKind::Expression(stored) => stored,
            _ => return None,
        };
        let HirExprKind::Assign(store) = &mut stored.kind else {
            return None;
        };
        let HirLValue::Local(name) = store.target else {
            return None;
        };
        Some(Named {
            name,
            declared: NameDeclared::Earlier,
            value: &mut store.value,
        })
    }
}

impl Binder<'_> {
    /// Name each handle the value `stmt` gives to a name may be read through, when the
    /// body may release it while the name lives. The statements returned go ahead of
    /// `stmt`.
    pub(super) fn hold_viewed(&mut self, stmt: &mut HirStmt) -> Vec<HirStmt> {
        let Some(named) = Named::by(stmt) else {
            return Vec::new();
        };
        if !self.viewing.releases || self.viewing.handed_out.contains(&named.name) {
            return Vec::new();
        }
        let is_one_view = named.value.value_children().is_none();
        if is_one_view && named.declared == NameDeclared::Here {
            return match self.handle_it_may_lose(named.value) {
                Some(handle) => self.name_owed(handle),
                None => Vec::new(),
            };
        }
        let mut waiting = Vec::new();
        self.hold_each_view(named.value, &mut waiting);
        match named.declared {
            NameDeclared::Here => waiting,
            NameDeclared::Earlier => {
                self.waiting_at_entry.append(&mut waiting);
                Vec::new()
            }
        }
    }

    /// Hold the handle of each value `value` may turn out to be, on the path that
    /// computes it. `waiting` receives the declarations of the names.
    fn hold_each_view(&mut self, value: &mut HirExpr, waiting: &mut Vec<HirStmt>) {
        if let Some(choices) = value.value_children_mut() {
            for choice in choices {
                self.hold_each_view(choice, waiting);
            }
            return;
        }
        if let Some(handle) = self.handle_it_may_lose(value) {
            waiting.push(self.fill_in_place(handle));
        }
    }

    /// The handle `value` is read through, when the body may release it. A number is
    /// copied, and a handle given to a name takes a count of its own.
    fn handle_it_may_lose<'v>(&self, value: &'v mut HirExpr) -> Option<&'v mut HirExpr> {
        if value.ty.is_primitive_or_void() || value.ty.is_strong_refcounted() {
            return None;
        }
        let handle = value.handle_read_through_mut()?;
        self.viewing.may_lose(handle).then_some(handle)
    }
}

#[cfg(test)]
#[path = "held_views_tests.rs"]
mod tests;
