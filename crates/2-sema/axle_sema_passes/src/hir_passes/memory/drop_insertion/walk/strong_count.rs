//! The walker's door to the count rule: state what is known of each name of a `Shared<T>`,
//! and do what the release engine answers.
//!
//! ```text
//!  let q = p;          ─┐
//!  case Held(q): …     ─┴─► CountFacts ─► CountTable ─► one RefcountDec at every exit,
//!                                                      or nothing
//! ```
//!
//! A strong count is *balanced*, one return per name, where a release of storage is *once*
//! per object. So these names file no claim: moving one is a borrow, and its count stays due.
//!
//! Entry: the declaration of the name, or the arm that binds it. Exit: every strong name the
//! body declares has one verdict, held against the body when the walk ends. A name with none,
//! or with facts that contradict each other, is an internal error at its declaration.

use std::collections::BTreeMap;
use std::mem;

use axle_diagnostics::Span;
use axle_hir_core::ids::LocalId;

use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind, HirVariableDecl};
use axle_hir::visitor::{walk_hir_stmt, HirVisit};

use axle_sema_facts::ownership::rc;
use axle_sema_ownership::{CountFacts, CountOrigin, CountPair, CountTaker, CountVerdict};

use super::walker::Walker;
use crate::error::SemanticError;

/// The strong names a body declares, each with the place of its declaration.
#[derive(Debug, Default)]
pub(in super::super) struct StrongNames {
    declared: BTreeMap<LocalId, Span>,
}

impl StrongNames {
    /// The strong names `body` declares, read before the walk rewrites it.
    pub(in super::super) fn of(body: &HirBlock) -> Self {
        let mut names = Self::default();
        names.visit_block(body);
        names
    }
}

impl HirVisit for StrongNames {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::VariableDecl(decl) = &stmt.kind {
            if decl.ty.is_strong_refcounted() {
                self.declared.insert(decl.local, stmt.span);
            }
        }
        walk_hir_stmt(self, stmt);
    }
}

impl Walker<'_> {
    /// Settle the count the `let` of a strong name gives it.
    ///
    /// With no initialiser each store into the name raises the count it brings.
    pub(super) fn settle_declared_count(&mut self, decl: &HirVariableDecl) {
        let origin = match &decl.init {
            Some(init) => rc::classify_init(init, &self.local_tys).count_origin(),
            None => CountOrigin::CameWithTheValue,
        };
        self.settle_count(decl.local, origin);
    }

    /// Settle the count a pattern binder took out of the value it matched.
    pub(super) fn settle_binder_count(&mut self, binder: LocalId) {
        self.settle_count(binder, CountOrigin::CameWithTheValue);
    }

    fn settle_count(&mut self, name: LocalId, origin: CountOrigin) {
        let pair = match self.net_zero_pairs.contains(&name) {
            true => CountPair::Dropped,
            false => CountPair::Standing,
        };
        let taker = match self.consumed_by_transition(name) {
            true => CountTaker::Transition,
            false => CountTaker::Nobody,
        };
        let facts = CountFacts {
            origin,
            pair,
            taker,
        };
        match self.counts.settle(name, facts) {
            CountVerdict::GivesBack => self.register_cleanup(name),
            // A refusal is reported once, when the body closes.
            CountVerdict::OwesNothing | CountVerdict::Refused(_) => {}
        }
    }

    /// End of the walk: hold the verdicts against `names`, every strong name of the body.
    /// A name an arm binds has no declaration, and is reported on the whole function.
    pub(in super::super) fn close_counts(&mut self, names: &StrongNames) {
        let residue = mem::take(&mut self.counts).close(names.declared.keys().copied());
        let body = self.fn_span;
        let declared_at = |name| names.declared.get(&name).copied().unwrap_or(body);

        let missing = residue.missing.into_iter();
        let unsettled = missing.map(|name| SemanticError::count_without_verdict(declared_at(name)));
        self.errors.extend(unsettled);

        let refused = residue.refused.into_iter();
        let contradicted =
            refused.map(|(name, why)| SemanticError::count_refused(why, declared_at(name)));
        self.errors.extend(contradicted);
    }
}

#[cfg(test)]
#[path = "strong_count_tests.rs"]
mod tests;
