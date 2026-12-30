//! The locals a moved binding may still name through the call that gave it
//! its value.
//!
//! `let b = a.me()` names `a` a second time when `me` returns its receiver,
//! and the ledger joins the two names at the declaration
//! (`Walker::join_backing`), so moving `b` withholds `a`. That join needs one
//! name to join onto. A result that may name several arguments, or a store
//! `b = a.me()` the declaration never saw, has no such name: moving `b` may
//! move any of them, and each is withheld here instead.
//!
//! A store whose result is exactly one argument (`ResultAlias::Input`) gives
//! the target that argument's value: a drop flag can serve the move, the store
//! joining the two names' sets, so such an argument is also reported joinable.
//!
//! Entry: the untouched body, the callee verdicts and the locals the body
//! moves. Exit: the locals those moves may take along, closed over chains of
//! such bindings, and those of them only exact stores reach. Which way it errs:
//! a withheld argument the result did not name leaks; one left out would be
//! released by its scope and by the new owner of the result.

use std::collections::{HashMap, HashSet};

use axle_hir_core::ids::LocalId;

use axle_hir::expr::{HirExpr, HirExprKind, HirLValue};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};

use crate::hir_passes::memory::drop_insertion::program::callee_returns::CalleeReturns;

/// The locals a move takes along through the results its binding was given.
pub(in super::super) struct TakenAlong {
    /// Every local a move may take along.
    pub(in super::super) withheld: HashSet<LocalId>,
    /// The withheld locals only stores of exactly that local reach: a move a
    /// drop flag can serve once the store joins the two sets.
    pub(in super::super) joinable: HashSet<LocalId>,
}

/// The locals `moved` may take along through the results they were given.
pub(in super::super) fn withheld_through_results(
    body: &HirBlock,
    results: CalleeReturns<'_>,
    moved: &HashSet<LocalId>,
) -> TakenAlong {
    let mut names = ResultNames {
        results,
        named: HashMap::new(),
        exact: HashSet::new(),
        inexact: HashSet::new(),
    };
    names.visit_block(body);
    let mut withheld = HashSet::new();
    let mut pending: Vec<LocalId> = moved.iter().copied().collect();
    while let Some(local) = pending.pop() {
        for argument in names.named.get(&local).into_iter().flatten() {
            if withheld.insert(*argument) {
                pending.push(*argument);
            }
        }
    }
    let joinable = withheld
        .iter()
        .filter(|local| names.exact.contains(local) && !names.inexact.contains(local))
        .copied()
        .collect();
    TakenAlong { withheld, joinable }
}

/// Per binding, the argument locals a call result it was given may name, for
/// the results the declaration join cannot answer.
struct ResultNames<'a> {
    results: CalleeReturns<'a>,
    named: HashMap<LocalId, Vec<LocalId>>,
    /// The arguments a store of exactly them names.
    exact: HashSet<LocalId>,
    /// The arguments any other result names.
    inexact: HashSet<LocalId>,
}

impl ResultNames<'_> {
    fn note(&mut self, local: LocalId, value: &HirExpr, joined_at_declaration: bool) {
        let joined_by_the_walk = match joined_at_declaration {
            true => self.results.local_named_by(value).is_some(),
            false => value.stored_local().is_some(),
        };
        if joined_by_the_walk {
            return;
        }
        let locals = self.results.locals_named_by(value);
        match self.results.local_that_is(value) {
            Some(argument) => {
                self.exact.insert(argument);
            }
            None => self.inexact.extend(locals.iter().copied()),
        }
        self.named.entry(local).or_default().extend(locals);
    }
}

impl HirVisit for ResultNames<'_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::VariableDecl(decl) = &stmt.kind {
            if let Some(init) = &decl.init {
                self.note(decl.local, init, true);
            }
        }
        walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Assign(assign) = &expr.kind {
            if let HirLValue::Local(target) = &assign.target {
                self.note(*target, &assign.value, false);
            }
        }
        walk_hir_expr(self, expr);
    }
}
