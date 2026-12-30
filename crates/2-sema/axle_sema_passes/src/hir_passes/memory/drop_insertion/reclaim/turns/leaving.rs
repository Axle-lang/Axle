//! Which locals hold a value the body may give away, asked before a loop hands
//! their releases to a snapshot.
//!
//! A snapshot releases its storage at every exit of the block. A value that also
//! leaves through a name, that one or another the value was copied to, would then
//! have two releasers. The answer covers the whole body, whatever the order: a
//! name that leaves after the loop is as unsafe as one that leaves inside it.
//!
//! Entry: the body before any release is inserted. Exit: a set that errs towards
//! holding too many locals, which leaks what the loop mixes.

use std::collections::HashSet;

use axle_hir_core::ids::LocalId;

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::HirFunction;
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};

use axle_sema_facts::cfg::loop_parts::LoopParts;

use axle_sema_ownership::reach::Reach;

use crate::hir_passes::memory::drop_insertion::walk::exit_retention::ExitRetention;

/// The locals whose value may leave the body: one a door takes, one a `drop`
/// names, one an exit hands out, and every local such a value may have been read
/// from.
#[derive(Debug, Default)]
pub(in super::super::super) struct LeavingValues {
    locals: HashSet<LocalId>,
}

impl LeavingValues {
    /// Those of `f`, `taken` being the locals something else than their scope
    /// releases. `None` when no loop of `f` stores a name into another: no turn
    /// can mix two storages, and nobody asks.
    pub(in super::super::super) fn of(
        f: &HirFunction,
        taken: impl Iterator<Item = LocalId>,
        exits: ExitRetention<'_>,
    ) -> Option<Self> {
        if !NamesStoredInLoops::found_in(&f.body) {
            return None;
        }
        let mut routes = ValueRoutes {
            exits,
            leaving: taken.collect(),
            read_from: Reach::new(),
        };
        routes.visit_block(&f.body);
        if let Some(result) = &f.body.result {
            routes.leave(result);
        }
        routes.read_from.close(&mut routes.leaving);
        Some(Self {
            locals: routes.leaving,
        })
    }

    pub(super) fn contains(&self, local: LocalId) -> bool {
        self.locals.contains(&local)
    }
}

/// Where the values of a body's locals go.
struct ValueRoutes<'a> {
    exits: ExitRetention<'a>,
    leaving: HashSet<LocalId>,
    /// Each local, with those its value may have been read from.
    read_from: Reach<LocalId>,
}

impl ValueRoutes<'_> {
    fn leave(&mut self, value: &HirExpr) {
        let named = self.locals_named_by(value);
        self.leaving.extend(named);
    }

    fn read(&mut self, target: LocalId, value: &HirExpr) {
        let named = self.locals_named_by(value);
        self.read_from.record(target, named);
    }

    /// The locals whose storage `value` may name; none for plain data read out of
    /// one.
    fn locals_named_by(&self, value: &HirExpr) -> HashSet<LocalId> {
        match self.exits.facts.names_no_storage(&value.ty) {
            true => HashSet::new(),
            false => self.exits.locals_kept_by(value),
        }
    }
}

impl HirVisit for ValueRoutes<'_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let Some(dropped) = stmt.kind.dropped_by_hand() {
            self.leaving.extend(dropped.peel_to_local());
        }
        match &stmt.kind {
            HirStmtKind::Return(Some(value)) => self.leave(value),
            HirStmtKind::Throw(thrown) => self.leave(&thrown.value),
            HirStmtKind::VariableDecl(decl) => {
                if let Some(init) = &decl.init {
                    self.read(decl.local, init);
                }
            }
            _ => {}
        }
        walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Assign(assign) = &expr.kind {
            if let Some(target) = assign.target.as_local() {
                self.read(target, &assign.value);
            }
        }
        walk_hir_expr(self, expr);
    }
}

/// Whether some loop stores a value read from a local into another.
#[derive(Default)]
struct NamesStoredInLoops {
    /// How many loops enclose the visit.
    depth: usize,
    found: bool,
}

impl NamesStoredInLoops {
    fn found_in(body: &HirBlock) -> bool {
        let mut names = Self::default();
        names.visit_block(body);
        names.found
    }
}

impl HirVisit for NamesStoredInLoops {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        let entered = usize::from(LoopParts::of(&stmt.kind).is_some());
        self.depth += entered;
        walk_hir_stmt(self, stmt);
        self.depth -= entered;
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Assign(assign) = &expr.kind {
            self.found |= self.depth > 0
                && assign.target.as_local().is_some()
                && !assign.value.ty.is_primitive_or_void()
                && !assign.value.locals_mentioned().is_empty();
        }
        walk_hir_expr(self, expr);
    }
}
