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
//! A name the function hands out is asked one question more. The exit keeps the count of
//! an object the caller goes on reading, and nobody gives it back:
//!
//! ```text
//!  is the view lost while the name lives?   no ──► left as it was written
//!                                           yes ─► held, and the count stays: a leak,
//!                                                  where the caller read a freed object
//! ```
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

use axle_sema_ownership::Reach;

use super::Binder;
use crate::hir_passes::memory::caller_reach::ViewLife;

/// What a body does with the names it gives to views.
#[derive(Default)]
pub(super) struct ViewingBody {
    /// Whether running the body may release an object some place holds.
    releases: bool,
    /// The names a value the function hands out may come from, and whose view nothing
    /// takes away before.
    handed_out_intact: HashSet<LocalId>,
    /// The counted handles the body stores over.
    rewritten: HashSet<LocalId>,
}

impl ViewingBody {
    /// Read `function`, and ask `life` which views its run may take away.
    pub(super) fn of(function: &HirFunction, life: &mut ViewLife<'_>) -> Self {
        if !life.may_release_a_holder(function.id) {
            return Self::default();
        }
        let mut names = NamesOfABody::default();
        walk_hir_function(&mut names, function);

        let mut handed_out = names.read_out_of.closure_of(names.handed_out);
        handed_out.retain(|name| !life.may_release_a_holder_under(function.id, *name));
        Self {
            releases: true,
            handed_out_intact: handed_out,
            rewritten: names.rewritten,
        }
    }

    /// Whether a view may outlive the count of `handle`, a handle it is read through:
    /// it stands in a place, or in a name the body stores over.
    fn may_lose(&self, handle: &HirExpr) -> bool {
        handle.place_step().is_some()
            || handle
                .reads_local()
                .is_some_and(|name| self.rewritten.contains(&name))
    }
}

/// What one walk of a body notes about its names.
#[derive(Default)]
struct NamesOfABody {
    /// The names read by a value the function hands out.
    handed_out: HashSet<LocalId>,
    /// `let m = l.part;`: `m` may be part of what `l` names.
    read_out_of: Reach<LocalId>,
    /// The names the body stores over.
    rewritten: HashSet<LocalId>,
}

impl NamesOfABody {
    fn note_given(&mut self, name: LocalId, value: &HirExpr) {
        self.read_out_of.record(name, NamesRead::by(value));
    }
}

impl HirVisit for NamesOfABody {
    fn visit_block(&mut self, block: &HirBlock) {
        if let Some(value) = &block.result {
            self.handed_out.extend(NamesRead::by(value));
        }
        walk_hir_block(self, block);
    }

    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::Return(Some(value)) = &stmt.kind {
            self.handed_out.extend(NamesRead::by(value));
        }
        if let HirStmtKind::VariableDecl(decl) = &stmt.kind {
            if let Some(value) = &decl.init {
                self.note_given(decl.local, value);
            }
        }
        walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Assign(store) = &expr.kind {
            if let Some(name) = store.target.as_local() {
                self.rewritten.insert(name);
                self.note_given(name, &store.value);
            }
        }
        walk_hir_expr(self, expr);
    }
}

/// Every local an expression reads.
#[derive(Default)]
struct NamesRead {
    locals: HashSet<LocalId>,
}

impl NamesRead {
    /// The locals `value` may be part of: none for a number, which is copied.
    fn by(value: &HirExpr) -> HashSet<LocalId> {
        let mut names = Self::default();
        if !value.ty.is_primitive_or_void() {
            names.visit_expr(value);
        }
        names.locals
    }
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
        if !self.viewing.releases || self.viewing.handed_out_intact.contains(&named.name) {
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
