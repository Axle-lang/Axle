//! The statement stores that join two owners: `b = a;` between two names of one
//! block makes them one value from the store on (`OwnerSet::keep_joined_pairs`).
//!
//! A module of its own because which copies may join is its own question: the
//! scan gathers every `target = source;` statement, this half decides which of
//! them stand for a join, and the rest entangle the names they touch.

use std::collections::HashSet;

use axle_hir::{HirExpr, HirExprKind, HirLValue, LocalId};

use super::Scan;

/// A store `target = source;` of one name into another.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct CopyStore {
    pub(super) target: LocalId,
    pub(super) source: LocalId,
}

/// A [`CopyStore`] written as a statement, with its place in the body.
pub(super) struct StatementCopy {
    pub(super) store: CopyStore,
    /// The block depth the statement sits at.
    pub(super) depth: usize,
    /// How many calls had moved the target before the statement.
    pub(super) target_moves_before: usize,
}

impl Scan<'_> {
    /// The statement copies that may join two sets, before the sets are known
    /// to be served.
    pub(super) fn approved_joins(&self) -> Vec<CopyStore> {
        self.statement_copies
            .iter()
            .filter(|copy| self.copy_joins_two_owners(copy))
            .map(|copy| copy.store)
            .collect()
    }

    fn copy_joins_two_owners(&self, copy: &StatementCopy) -> bool {
        let CopyStore { target, source } = copy.store;
        let owns_its_storage = |local: LocalId| {
            self.acquired.contains(&local)
                && !self.copies.contains_key(&local)
                && !self.loop_inits.contains(&local)
                && self.declared_at.get(&local) == Some(&copy.depth)
        };
        let target_is_stored_once = self
            .copy_stores
            .iter()
            .filter(|other| other.target == target)
            .count()
            == 1;
        target != source
            && owns_its_storage(target)
            && owns_its_storage(source)
            && copy.target_moves_before == 0
            && self.stores.get(&target) == Some(&1)
            && !self.stores.contains_key(&source)
            && target_is_stored_once
    }

    /// The names a copy store entangles: both ends of every copy no join covers.
    pub(super) fn entangled_by_copies(&self, joins: &[CopyStore]) -> HashSet<LocalId> {
        self.copy_stores
            .iter()
            .filter(|copy| !joins.contains(copy))
            .flat_map(|copy| [copy.target, copy.source])
            .collect()
    }

    /// Record `expr` when it is a statement `target = source;`.
    ///
    /// Asked of statements only: a block's tail is noted before the statements
    /// ahead of it are walked, so the moves of the target seen so far would not
    /// be the moves that precede the store.
    pub(super) fn note_statement_copy(&mut self, expr: &HirExpr) {
        let HirExprKind::Assign(assign) = &expr.kind else {
            return;
        };
        let HirLValue::Local(target) = &assign.target else {
            return;
        };
        let Some(source) = assign.value.peel_to_local() else {
            return;
        };
        let target_moves_before = self
            .call_moves_anywhere
            .get(target)
            .copied()
            .unwrap_or_default();
        self.statement_copies.push(StatementCopy {
            store: CopyStore {
                target: *target,
                source,
            },
            depth: self.depth,
            target_moves_before,
        });
    }
}
