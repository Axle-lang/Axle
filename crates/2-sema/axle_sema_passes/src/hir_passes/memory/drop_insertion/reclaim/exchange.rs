//! `let t = a; a = b; b = t;` — owned locals that trade their values.
//!
//! The proof is the ledger's ([`ReleaseLedger::exchange`]); this file reads the
//! run of stores out of a block and says which names may take part. A run is
//! consecutive statements that each store one local into another: nothing
//! between two of them can raise or leave the block, so no exit sees the names
//! halfway.
//!
//! Entry: a statement about to be walked, with the statements after it. Exit:
//! when a run starting there is an exchange, the ledger has moved its names and
//! each of its stores is filed as handing its old value on, so the store walk
//! leaves them alone; otherwise nothing.
//!
//! [`ReleaseLedger::exchange`]: axle_sema_ownership::ledger::ReleaseLedger::exchange

use axle_hir_core::ids::LocalId;
use axle_hir_core::ty::HirType;

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::stmt::{HirStmt, HirStmtKind};

use axle_sema_ownership::ledger::{Exchange, StoredName};

use crate::hir_passes::memory::drop_insertion::decision::facts::displaced_handed_on_site;
use crate::hir_passes::memory::drop_insertion::ledger::release::Backed;
use crate::hir_passes::memory::drop_insertion::walk::site_decision::DisplacedStore;
use crate::hir_passes::memory::drop_insertion::walk::walker::Walker;

/// The fewest stores that can trade two values.
const SHORTEST_EXCHANGE: usize = 2;

/// One store of a run, and the names it moves.
struct RunStore<'e> {
    store: &'e HirExpr,
    target: LocalId,
    src: LocalId,
}

impl<'e> RunStore<'e> {
    /// `expr` read as a store of one bare local into another.
    fn of(expr: &'e HirExpr) -> Option<Self> {
        let HirExprKind::Assign(assign) = &expr.kind else {
            return None;
        };
        Some(Self {
            store: expr,
            target: assign.target.as_local()?,
            src: assign.value.peel_casts().reads_local()?,
        })
    }

    fn names(&self) -> StoredName<Backed> {
        StoredName {
            name: Backed::Local(self.target),
            of: Backed::Local(self.src),
        }
    }
}

/// The expression a statement evaluates and discards.
fn discarded(stmt: &HirStmt) -> Option<&HirExpr> {
    match &stmt.kind {
        HirStmtKind::Expression(expr) => Some(expr),
        _ => None,
    }
}

impl Walker<'_> {
    /// Settle the exchange that starts at `first`, when one does. `rest` and
    /// `tail` are what the block runs after it.
    ///
    /// The shortest run that proves is the one taken: what follows it is read
    /// against the names as the exchange left them.
    pub(in super::super) fn settle_exchange(
        &mut self,
        first: &HirStmt,
        rest: &[HirStmt],
        tail: Option<&HirExpr>,
    ) {
        let after = rest.iter().map(discarded).chain([tail]);
        let run: Vec<RunStore> = [discarded(first)]
            .into_iter()
            .chain(after)
            .map_while(|expr| expr.and_then(RunStore::of))
            .take_while(|store| self.may_trade(store))
            .collect();
        for length in SHORTEST_EXCHANGE..=run.len() {
            let stores = &run[..length];
            let names: Vec<_> = stores.iter().map(RunStore::names).collect();
            match self.releases.exchange(&names) {
                Exchange::Settled => return self.file_exchange(stores),
                Exchange::Refused => {}
            }
        }
    }

    /// `true` when the ledger alone answers for the names `store` moves: they
    /// are typed alike, no other door settles the store, and neither is
    /// released by a count, an accumulator or the author.
    fn may_trade(&self, store: &RunStore) -> bool {
        let ty = self.local_tys.get(&store.target);
        let counted = ty.is_none_or(HirType::is_strong_refcounted);
        let alike = ty == self.local_tys.get(&store.src);
        let by_ledger = [store.target, store.src].into_iter().all(|local| {
            self.flag_of(local).is_none()
                && self.drop_flags.join_source(local).is_none()
                && !self.string_accumulators.contains(local)
                && !self.releases.is_withheld(&Backed::Local(local))
        });
        alike && !counted && by_ledger && !self.handed_on.contains(&store.store.id)
    }

    /// Every value a store of the exchange displaces is one of its owners' to
    /// release.
    fn file_exchange(&mut self, stores: &[RunStore]) {
        for RunStore { store, .. } in stores {
            self.handed_on.insert(store.id);
            self.file_displaced_store(DisplacedStore::of(store), &displaced_handed_on_site());
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::HirNodeId;

    use axle_hir::expr::{HirAssignExpr, HirLValue};

    use axle_sema_ownership::ledger::Origin;

    use super::*;
    use crate::hir_passes::memory::drop_insertion::ledger::release::{ReleasePlan, Withheld};
    use crate::hir_passes::memory::drop_insertion::ledger::scope::CleanupEntry;
    use crate::hir_passes::memory::drop_insertion::test_support::{
        local_operand, owned_buffer, with_walker,
    };

    const A: LocalId = LocalId::new(0);
    const B: LocalId = LocalId::new(1);
    const TEMPORARY: LocalId = LocalId::new(2);

    fn sp() -> Span {
        Span::new(0, 1)
    }

    /// `target = src`, a node of its own.
    fn store(target: LocalId, src: LocalId) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(100 + target.0),
            sp(),
            HirType::Unit,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Local(target),
                value: Box::new(local_operand(src.0)),
            }),
        )
    }

    fn statement(expr: HirExpr) -> HirStmt {
        HirStmt::new(HirStmtKind::Expression(expr), sp())
    }

    /// `a` and `b` own a buffer each, and `t` is a second name of `a`'s.
    fn declare_swap(w: &mut Walker<'_>) {
        w.exits.open().expect("a serial is available");
        for owner in [A, B] {
            let name = Backed::Local(owner);
            w.releases.originate(name, Origin::Acquired);
            assert!(w.releases.claim(name, ReleasePlan::ByType).is_granted());
            w.register_cleanup(owner);
        }
        let _ = w.releases.alias(Backed::Local(TEMPORARY), Backed::Local(A));
        for local in [A, B, TEMPORARY] {
            w.local_tys.insert(local, owned_buffer());
            w.decl_scope.insert(local, w.current_scope());
        }
    }

    /// The names the open blocks would release.
    fn pending(w: &Walker<'_>) -> Vec<LocalId> {
        w.exits
            .entries()
            .filter_map(CleanupEntry::released_local)
            .collect()
    }

    fn settled(w: &Walker<'_>) -> bool {
        w.releases.holder(&Backed::Local(TEMPORARY)) == Some(&Backed::Local(B))
    }

    #[test]
    fn test_settle_exchange_swap_files_both_stores_and_keeps_both_releases() {
        with_walker(|w| {
            declare_swap(w);
            let (first, second) = (store(A, B), store(B, TEMPORARY));
            let ids = [first.id, second.id];
            w.settle_exchange(&statement(first), &[statement(second)], None);
            assert!(settled(w));
            assert!(ids.iter().all(|id| w.handed_on.contains(id)));
            assert_eq!(pending(w), vec![A, B]);
        });
    }

    /// A `Unit` block parks its last statement in its result.
    #[test]
    fn test_settle_exchange_reads_the_store_parked_in_the_tail() {
        with_walker(|w| {
            declare_swap(w);
            let tail = store(B, TEMPORARY);
            w.settle_exchange(&statement(store(A, B)), &[], Some(&tail));
            assert!(settled(w));
        });
    }

    #[test]
    fn test_settle_exchange_a_statement_between_the_stores_refuses() {
        with_walker(|w| {
            declare_swap(w);
            let between = statement(local_operand(A.0));
            let rest = [between, statement(store(B, TEMPORARY))];
            w.settle_exchange(&statement(store(A, B)), &rest, None);
            assert!(!settled(w));
            assert!(w.handed_on.is_empty());
        });
    }

    #[test]
    fn test_settle_exchange_a_lone_copy_refuses() {
        with_walker(|w| {
            declare_swap(w);
            w.settle_exchange(&statement(store(A, B)), &[], None);
            assert!(w.handed_on.is_empty());
        });
    }

    /// A `Shared<T>` handle is released by its count, which no store moves.
    #[test]
    fn test_settle_exchange_counted_handles_refuse() {
        with_walker(|w| {
            declare_swap(w);
            for local in [A, B, TEMPORARY] {
                let shared = HirType::HeapShared(Box::new(HirType::I32));
                w.local_tys.insert(local, shared);
            }
            let rest = [statement(store(B, TEMPORARY))];
            w.settle_exchange(&statement(store(A, B)), &rest, None);
            assert!(w.handed_on.is_empty());
        });
    }

    #[test]
    fn test_settle_exchange_names_typed_apart_refuse() {
        with_walker(|w| {
            declare_swap(w);
            w.local_tys.insert(B, HirType::String);
            let rest = [statement(store(B, TEMPORARY))];
            w.settle_exchange(&statement(store(A, B)), &rest, None);
            assert!(w.handed_on.is_empty());
        });
    }

    #[test]
    fn test_settle_exchange_an_owner_released_by_hand_refuses() {
        with_walker(|w| {
            declare_swap(w);
            let displaced = w
                .releases
                .withhold(Backed::Local(B), Withheld::ReleasedByHand);
            w.honour(displaced);
            let rest = [statement(store(B, TEMPORARY))];
            w.settle_exchange(&statement(store(A, B)), &rest, None);
            assert!(w.handed_on.is_empty());
        });
    }
}
