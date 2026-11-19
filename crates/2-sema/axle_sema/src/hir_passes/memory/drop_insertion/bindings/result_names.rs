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
//! Entry: the untouched body, the callee verdicts and the locals the body
//! moves. Exit: the locals those moves may take along, closed over chains of
//! such bindings. Which way it errs: a withheld argument the result did not
//! name leaks; one left out would be released by its scope and by the new
//! owner of the result.

use std::collections::{HashMap, HashSet};

use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};
use axle_hir::{HirBlock, HirExpr, HirExprKind, HirLValue, HirStmt, HirStmtKind, LocalId};

use crate::hir_passes::memory::drop_insertion::program::callee_returns::CalleeReturns;

/// The locals `moved` may take along through the results they were given.
pub(in super::super) fn withheld_through_results(
    body: &HirBlock,
    results: CalleeReturns<'_>,
    moved: &HashSet<LocalId>,
) -> HashSet<LocalId> {
    let mut names = ResultNames {
        results,
        named: HashMap::new(),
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
    withheld
}

/// Per binding, the argument locals a call result it was given may name, for
/// the results the declaration join cannot answer.
struct ResultNames<'a> {
    results: CalleeReturns<'a>,
    named: HashMap<LocalId, Vec<LocalId>>,
}

impl ResultNames<'_> {
    fn note(&mut self, local: LocalId, value: &HirExpr, joined_at_declaration: bool) {
        let arguments = self.results.arguments_named_by(value);
        if joined_at_declaration && arguments.len() == 1 {
            return;
        }
        let locals = arguments.iter().filter_map(|arg| arg.peel_to_local());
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
