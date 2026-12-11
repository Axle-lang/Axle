//! The one-level fill: a `for (i of 0..count)` or a counted `while (i < count)`
//! whose body stores `buffer[i]` exactly once per iteration.
//!
//! The body half of the proof is shared by both spellings
//! ([`FillTarget::is_stored_once_by`]); each spelling proves its own range.

use std::collections::HashSet;

use axle_hir_core::ids::LocalId;

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::stmt::{HirForPattern, HirStmt, HirStmtKind};

use axle_sema_facts::loops::counted;
use axle_sema_facts::place::addr_taken::AddressTaken;

use super::local_uses;
use super::quiet_callees::QuietCallees;
use super::store::StoreIndexRule;
use super::target::FillTarget;

/// The locals known to hold `0`: declared as the literal `0` and not written
/// since — the starting value a counted `while` needs of its counter.
#[derive(Default)]
pub(super) struct ZeroedLocals {
    locals: HashSet<LocalId>,
}

impl ZeroedLocals {
    fn contains(&self, local: LocalId) -> bool {
        self.locals.contains(&local)
    }

    /// Steps past `stmt`: drops every local it writes, then adds the one it
    /// declares as the literal `0`.
    pub(super) fn step_over(&mut self, stmt: &HirStmt) {
        let written_here =
            |local: LocalId| counted::writes_to(local, std::slice::from_ref(stmt), &[]) > 0;
        self.locals.retain(|&local| !written_here(local));
        let HirStmtKind::VariableDecl(decl) = &stmt.kind else {
            return;
        };
        let starts_at_zero = decl
            .init
            .as_ref()
            .is_some_and(|init| init.as_int_literal() == Some(0));
        if starts_at_zero {
            self.locals.insert(decl.local);
        }
    }
}

impl FillTarget {
    /// `true` when `stmt` is `for (i of 0..count) { … }` whose body stores
    /// every index of the buffer exactly once and never reads the buffer.
    pub(super) fn is_filled_by_for_loop(self, stmt: &HirStmt, quiet: &QuietCallees) -> bool {
        let HirStmtKind::ForOf(for_of) = &stmt.kind else {
            return false;
        };
        let HirForPattern::Identifier(induction) = for_of.pattern else {
            return false;
        };
        let HirExprKind::RangeBinary(range) = &for_of.iterable.kind else {
            return false;
        };
        if !self.count.is_covered_by(range) {
            return false;
        }
        let body = &for_of.body;
        let count_rebound = self
            .count
            .binding()
            .is_some_and(|bound| local_uses::block_mutates_binding(body, bound));
        let tail_reads_buffer = match &body.result {
            Some(tail) => local_uses::expr_references_local(tail, self.local),
            None => false,
        };
        if !local_uses::block_runs_every_iteration_unchanged(body, induction)
            || count_rebound
            || tail_reads_buffer
        {
            return false;
        }
        self.is_stored_once_by(&body.stmts, &mut InductionIndex { induction }, quiet)
    }

    /// `true` when `stmt` is `while (i < count) { …; i = i + 1 }` whose body
    /// stores `buffer[i]` exactly once and never reads the buffer, with `i`
    /// known to be `0` when the loop starts.
    ///
    /// The `while` spelling of [`Self::is_filled_by_for_loop`]: the induction is
    /// written only by its own unit step ([`counted::of_while`]) and was zero on
    /// entry, so the body runs once per index of `0..count`.
    pub(super) fn is_filled_by_while_loop(
        self,
        stmt: &HirStmt,
        zeroed: &ZeroedLocals,
        addr_taken: &AddressTaken,
        quiet: &QuietCallees,
    ) -> bool {
        let HirStmtKind::While(looping) = &stmt.kind else {
            return false;
        };
        let Some(shape) = counted::of_while(looping, addr_taken) else {
            return false;
        };
        let counts_up_from_zero = shape.step == 1 && zeroed.contains(shape.induction);
        if !counts_up_from_zero || !self.count.is_limit(shape.limit) {
            return false;
        }
        // The same split `of_while` just took the step out of — read from it
        // rather than re-derived, so this body half and the header half cannot
        // come from two readings of one loop.
        let Some((_, before_step)) = counted::trailing_step(&looping.body) else {
            return false;
        };
        let count_rebound = self
            .count
            .binding()
            .is_some_and(|bound| local_uses::stmts_mutate_binding(before_step, bound));
        // A body that can leave early is the one way an iteration skips its store.
        if before_step.iter().any(local_uses::stmt_can_divert) || count_rebound {
            return false;
        }
        let induction = shape.induction;
        self.is_stored_once_by(before_step, &mut InductionIndex { induction }, quiet)
    }
}

/// The one-level rule: the store writes at the induction itself, since a store
/// at any other index may skip a cell or write one twice.
struct InductionIndex {
    induction: LocalId,
}

impl StoreIndexRule for InductionIndex {
    fn accepts(&self, index: &HirExpr) -> bool {
        index.is_local(self.induction)
    }
}
