//! The stores between names a loop runs on each turn, as the ledger plays them.
//!
//! Entry: a loop the walk has not reached, or a statement that holds some. Exit:
//! the stores of one turn, in runs. Consecutive stores that may trade their values
//! make one run, which is what an exchange is proven over; any other store is a
//! run of its own. The program is only read.

use std::mem;

use axle_hir_core::ids::LocalId;
use axle_hir_core::ty::HirType;

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};

use axle_sema_facts::cfg::loop_parts::LoopParts;

use axle_sema_ownership::ledger::StoredName;

use crate::hir_passes::memory::drop_insertion::ledger::release::Backed;
use crate::hir_passes::memory::drop_insertion::reclaim::exchange::RunStore;
use crate::hir_passes::memory::drop_insertion::walk::walker::Walker;

/// The runs of stores of one turn.
pub(super) type Turn = Vec<Vec<StoredName<Backed>>>;

/// The turns of the outermost loops of a statement, in source order.
pub(super) struct LoopTurns<'w, 'a> {
    walker: &'w Walker<'a>,
    turns: Vec<Turn>,
}

impl<'w, 'a> LoopTurns<'w, 'a> {
    /// Those of `stmt`, itself included.
    pub(super) fn of(walker: &'w Walker<'a>, stmt: &HirStmt) -> Vec<Turn> {
        let mut found = Self {
            walker,
            turns: Vec::new(),
        };
        found.visit_stmt(stmt);
        found.turns
    }
}

impl HirVisit for LoopTurns<'_, '_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        match LoopParts::of(&stmt.kind) {
            Some(parts) => self.turns.push(TurnStores::of(self.walker, parts)),
            None => walk_hir_stmt(self, stmt),
        }
    }
}

/// Gathers the runs of one turn.
pub(super) struct TurnStores<'w, 'a> {
    walker: &'w Walker<'a>,
    runs: Turn,
    /// The run the next statement may still extend.
    open: Vec<StoredName<Backed>>,
}

impl<'w, 'a> TurnStores<'w, 'a> {
    /// The runs of one turn of the loop `parts` describes.
    pub(super) fn of(walker: &'w Walker<'a>, parts: LoopParts<'_>) -> Turn {
        let mut stores = Self {
            walker,
            runs: Vec::new(),
            open: Vec::new(),
        };
        stores.visit_block(parts.body);
        for part in [parts.update, parts.test].into_iter().flatten() {
            stores.visit_expr(part);
        }
        stores.runs
    }

    /// `expr` extends the open run when it is a store an exchange may be made
    /// of. `false` when it is anything else.
    fn extends_the_run(&mut self, expr: &HirExpr) -> bool {
        let traded = RunStore::of(expr).filter(|store| self.walker.may_trade(store));
        match traded {
            Some(store) => {
                self.open.push(store.names());
                true
            }
            None => {
                self.close_the_run();
                false
            }
        }
    }

    fn close_the_run(&mut self) {
        let run = mem::take(&mut self.open);
        if !run.is_empty() {
            self.runs.push(run);
        }
    }

    /// `true` when a turn cannot leave `target` releasing the storage of another
    /// owner: a counted handle takes a count of its own, and a drop flag says at
    /// each exit whether the name owns what it holds.
    fn answers_for_itself(&self, target: LocalId) -> bool {
        let counted = self
            .walker
            .local_tys
            .get(&target)
            .is_some_and(HirType::is_strong_refcounted);
        counted || self.walker.flag_of(target).is_some()
    }

    /// `target` takes `value`: one store per name the value can be.
    fn note_store(&mut self, target: LocalId, value: &HirExpr) {
        if self.answers_for_itself(target) {
            return;
        }
        for named in self.walker.tables.callee_returns().values_named_by(value) {
            if let Some(of) = named.reads_local() {
                self.runs.push(vec![StoredName {
                    name: Backed::Local(target),
                    of: Backed::Local(of),
                }]);
            }
        }
    }
}

impl HirVisit for TurnStores<'_, '_> {
    fn visit_block(&mut self, block: &HirBlock) {
        self.close_the_run();
        for stmt in &block.stmts {
            self.visit_stmt(stmt);
        }
        if let Some(result) = &block.result {
            if !self.extends_the_run(result) {
                self.visit_expr(result);
            }
        }
        self.close_the_run();
    }

    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::Expression(expr) = &stmt.kind {
            if self.extends_the_run(expr) {
                return;
            }
        }
        self.close_the_run();
        walk_hir_stmt(self, stmt);
        if let HirStmtKind::VariableDecl(decl) = &stmt.kind {
            if let Some(init) = &decl.init {
                self.note_store(decl.local, init);
            }
        }
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        walk_hir_expr(self, expr);
        if let HirExprKind::Assign(assign) = &expr.kind {
            if let Some(target) = assign.target.as_local() {
                self.note_store(target, &assign.value);
            }
        }
    }
}
