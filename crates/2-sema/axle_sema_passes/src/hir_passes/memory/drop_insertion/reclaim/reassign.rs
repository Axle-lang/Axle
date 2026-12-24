//! Reassignment — `a = c` moves ONE name.
//!
//! `let b = a` and `a = c` look alike and are opposites, and this file is the
//! difference. The declaration makes one storage out of two names, and
//! collapsing them is what keeps the buffer from being freed twice; the store
//! collapses nothing — the buffer `a` held still exists, `b` still reaches it,
//! and it still owes exactly one release.
//!
//! Pipeline role: called by the statement dispatcher for every `Expression`
//! statement and by `rewrite_block` for a store parked in a block's result.
//! Entry: the expression as sema left it, with the ledger and the scope stack
//! in the state the walk has reached. Exit: the ledger has moved the names the
//! expression rebinds, and the scope stack agrees with it about what will be
//! emitted.
//!
//! The three outcomes are the ledger's report and not a case this file
//! recognises — a release passes to a name still reaching the old storage, or
//! that storage is abandoned, or the store was a machine no-op. What this file
//! owns is the *emission* consequence of each, which the kernel cannot know:
//! which block a release is owed at, and which of the two mechanisms that can
//! free a superseded buffer stands down.

use axle_hir_core::ids::LocalId;

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::visitor::HirVisit;

use super::store_rebind::StoreSite;
use crate::hir_passes::memory::drop_insertion::ledger::release::{Backed, Withheld};
use crate::hir_passes::memory::drop_insertion::program::collectors::AssignPairs;
use crate::hir_passes::memory::drop_insertion::walk::walker::Walker;

impl Walker<'_> {
    /// Move the name a reassignment rebinds onto the backing it now reaches,
    /// for every `Assign` node in `e` — not only a top-level `a = c`, but one
    /// nested in a compound expression (`(a = c) + d`), an argument
    /// (`f(a = c)`), or a value-position block arm.
    ///
    /// **The name moves; the names that read it do not.** `a = c` makes `a`
    /// reach `c`'s storage and changes nothing about a `b` that read `a`
    /// earlier: in machine terms `b` still holds the old buffer's address.
    /// Merging the two names — the operation a *declaration* calls for, where
    /// `let b = a` really does make one storage out of two names — would carry
    /// `b` along, and the old backing would answer every later question with
    /// the new one's facts. That is [`ReleaseLedger::repoint`] against
    /// [`ReleaseLedger::alias`], and the difference is not bookkeeping: an
    /// alloc and a free are a couple, and a backing every name has left is a
    /// free nobody emits.
    ///
    /// The store the expression *is* (`a = c;` as a statement) is not moved
    /// here: [`Walker::reclaim_reassigned_local`] moves it after building the
    /// release of the value it displaces.
    ///
    /// So the release does not travel with the name. Three outcomes, each one
    /// the ledger's report rather than a case this function recognises:
    ///
    /// * the moved name held the old backing's release and another name still
    ///   reaches it — the release passes to that name
    ///   ([`Repointed::successor`](axle_sema_ownership::ledger::Repointed::successor)) and is
    ///   registered in **its** declaring block, which is where it is owed and
    ///   nowhere else;
    /// * no name reaches the old backing any more
    ///   ([`Repointed::abandoned`](axle_sema_ownership::ledger::Repointed::abandoned)) — nothing can
    ///   emit its release, and the buffer leaks unless `local_reclaim` proves
    ///   the overwrite safe to reclaim before the store;
    /// * the name was rebound to storage it already reached — a machine no-op,
    ///   and the ledger is left exactly as it was.
    ///
    /// In every case the moved name stops holding the release it left behind.
    /// A nested store never takes over the one it joined (the backing keeps its
    /// releaser, its plan and its origin): it may sit under a branch of its
    /// expression, and a release handed to the target there would be emitted on
    /// the paths that skipped it.
    ///
    /// A strong `Shared<T>` / `Nullable<Shared<T>>` target is skipped before the
    /// ledger is asked: it files no release, and its scope entry releases the
    /// *final* value of the name, which a reassignment does not change. Dropping
    /// that entry would leak the last value the name holds.
    ///
    /// [`ReleaseLedger::alias`]: axle_sema_ownership::ledger::ReleaseLedger::alias
    /// [`ReleaseLedger::repoint`]: axle_sema_ownership::ledger::ReleaseLedger::repoint
    pub(in super::super) fn defuse_realiased_assigns(&mut self, e: &HirExpr) {
        self.defuse_assigns(e)
    }

    fn defuse_assigns(&mut self, e: &HirExpr) {
        // The store the expression *is* moves its name after the release of
        // the value it displaces has been built (`store_generation`), which
        // reads the plan the name has until it moves. The walk is pre-order,
        // so that store is the first pair; asked of the shape, not of a node
        // id a nested store may share.
        let is_own_pair = if let HirExprKind::Assign(a) = &e.kind {
            a.target.as_local().is_some() && a.value.peel_to_local().is_some()
        } else {
            false
        };
        let mut collector = AssignPairs::default();
        collector.visit_expr(e);
        let mut nested = collector.pairs.into_iter();
        if is_own_pair {
            nested.next();
        }
        for pair in nested {
            if pair.src == pair.target {
                continue;
            }
            // A nested store releases nothing of what it displaces, so whether
            // the old backing was handed on is not a question anyone asks.
            let _ = self.rebind_stored_name(pair, StoreSite::Nested);
        }
    }

    /// A release written against `target` elsewhere in this body — a `drop a`,
    /// a move into a callee, an `own ↔ Shared` transition — releases whatever
    /// `target` holds when it runs. After a reassignment that is the storage it
    /// just joined, so the withholding travels with the **name**.
    ///
    /// Against the *name*, not against the backing it reaches: `let b = a`
    /// puts two names on one storage, so a `drop b` withholds that backing and
    /// `withheld_reason` answers for both names. Carrying that onto `a = c`
    /// would withhold `c`'s storage for a free written against `b`, which does
    /// not move — a leak of `c`'s buffer. The ledger records both indexes, and
    /// `withheld_reason_against` is the one that says which name the author
    /// wrote it against.
    ///
    /// The mirror of the successor rule, and the same principle read from the
    /// other end: a backing's own release stays with the backing, because the
    /// storage is what owes it; a release performed *through a name* goes where
    /// the name goes, because the name is what performs it. `repoint` leaves
    /// the joined backing's facts alone by contract — it cannot know this one,
    /// which is not a fact about either storage.
    ///
    /// Flow-insensitive, like the withholding it carries: the `free` may be
    /// written before the store, in which case it released the old storage and
    /// the new one is now released by nobody. That is the direction to be
    /// wrong in — a leak, against the double free that withholding nothing
    /// would produce, since the by-hand release and the scope-exit one would
    /// both reach the joined storage.
    pub(super) fn carry_withholding(&mut self, target: LocalId, reason: Withheld) {
        let displaced = self.releases.withhold(Backed::Local(target), reason);
        self.honour(displaced);
    }

    /// Register the release an abandoned backing passed to `next` in the block
    /// `next` was declared in.
    ///
    /// Its own block, not the one the store sits in: a release emitted where
    /// the reassignment happens would run on paths that never reach `next`'s
    /// declaration, over a slot nothing wrote. A block that has already closed
    /// declines — the free would be emitted after the only exit that could
    /// have carried it — and the buffer leaks instead. That is the side to be
    /// wrong on: a leak is recoverable by a later reader and a double free is
    /// not, and the same choice is made for the same reason when a field store
    /// offers its displaced value to the locals still reading it (`field_store`).
    pub(super) fn inherit_release(&mut self, next: LocalId) -> bool {
        let Some(serial) = self.decl_scope.get(&next).copied() else {
            return false;
        };
        if !self.scope_is_open(serial) {
            return false;
        }
        self.file_inherited_release(next, serial)
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, LocalId};
    use axle_hir_core::ty::HirType;

    use axle_hir::expr::{HirExpr, HirExprKind, HirLValue};
    use axle_hir::stmt::HirStmt;

    use axle_sema_ownership::ledger::Origin;

    use crate::hir_passes::memory::drop_insertion::ledger::release::{
        Backed, ReleasePlan, Withheld,
    };
    use crate::hir_passes::memory::drop_insertion::ledger::scope::{CleanupEntry, ScopeSerial};
    use crate::hir_passes::memory::drop_insertion::test_support::{
        local_operand, owned_buffer, with_walker,
    };
    use crate::hir_passes::memory::drop_insertion::walk::walker::Walker;

    /// A reassignment `a = c`, the shape `defuse_realiased_assigns` is handed.
    fn assign(target: u32, src: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(200 + target),
            Span::new(0, 1),
            HirType::Unit,
            HirExprKind::Assign(axle_hir::expr::HirAssignExpr {
                target: HirLValue::Local(LocalId::new(target)),
                value: Box::new(local_operand(src)),
            }),
        )
    }

    /// Seed a binding the way the declaration path does: a granted claim on
    /// storage it acquired, a scope entry, and the block it was declared in.
    fn declare_owner(w: &mut Walker<'_>, slot: u32) {
        let name = Backed::Local(LocalId::new(slot));
        w.releases.originate(name, Origin::Acquired);
        assert!(w.releases.claim(name, ReleasePlan::ByType).is_granted());
        w.register_cleanup(LocalId::new(slot));
        w.decl_scope.insert(LocalId::new(slot), w.current_scope());
    }

    /// Seed `let b = a`: a second name on `a`'s storage, owing nothing.
    fn declare_alias(w: &mut Walker<'_>, slot: u32, of: u32) {
        let displaced = w.releases.alias(
            Backed::Local(LocalId::new(slot)),
            Backed::Local(LocalId::new(of)),
        );
        w.honour(displaced);
        w.decl_scope.insert(LocalId::new(slot), w.current_scope());
    }

    /// The statement walk's order for one top-level store: the ledger pass
    /// first, then the release of the displaced value and the move of the name.
    fn store(w: &mut Walker<'_>, e: &HirExpr) -> Vec<HirStmt> {
        w.defuse_realiased_assigns(e);
        let mut out = Vec::new();
        w.reclaim_reassigned_local(e, Span::new(0, 1), &mut out);
        out
    }

    fn push_scope(w: &mut Walker<'_>) -> ScopeSerial {
        w.exits.open().expect("a serial is available")
    }

    /// Every local the open scopes would release, innermost frame last.
    fn pending(w: &Walker<'_>) -> Vec<LocalId> {
        w.exits
            .entries()
            .filter_map(CleanupEntry::released_local)
            .collect()
    }

    /// `let a = m; let b = a; let c = m; a = c;` — `b` still holds the old
    /// buffer's address in machine terms, so the release `a` was carrying
    /// passes to `b` rather than travelling with `a` onto `c`'s storage.
    /// Merging the two names, which is what a *declaration* calls for, would
    /// leave the old buffer with no releaser at all: a leak, and every later
    /// question about `b` answered with `c`'s facts.
    #[test]
    fn test_reassignment_hands_the_release_to_the_name_that_still_reaches_it() {
        with_walker(|w| {
            push_scope(w);
            declare_owner(w, 0);
            declare_alias(w, 1, 0);
            declare_owner(w, 2);
            let _ = store(w, &assign(0, 2));
            assert_eq!(
                pending(w),
                vec![LocalId::new(0), LocalId::new(1)],
                "the moved name takes the release of what it joined, and the old backing's passes to the alias",
            );
        });
    }

    /// The same reassignment with nothing left reaching the old backing. It is
    /// abandoned — no name can emit its release, so nothing is registered and
    /// the buffer leaks unless `local_reclaim` proves the overwrite safe to
    /// reclaim. Inherent to overwriting a single owner, and the direction to be
    /// wrong in: a leak is recoverable, a double free is not.
    #[test]
    fn test_reassignment_with_no_surviving_name_registers_no_inheritor() {
        let errors = with_walker(|w| {
            push_scope(w);
            declare_owner(w, 0);
            declare_owner(w, 2);
            let _ = store(w, &assign(0, 2));
            assert_eq!(
                pending(w),
                vec![LocalId::new(0)],
                "an abandoned backing has no name to emit its release; the moved name releases what it joined",
            );
        });
        assert!(
            errors.is_empty(),
            "an abandoned backing is not a diagnostic"
        );
    }

    /// `let b = a; a = b;` — the name is rebound to storage it already
    /// reaches, which is a no-op in machine terms. The ledger is left exactly
    /// as it was, and in particular `a` keeps the release it holds: dropping
    /// its scope entry here would turn a no-op into a leak.
    #[test]
    fn test_reassignment_to_storage_the_name_already_reaches_keeps_its_release() {
        with_walker(|w| {
            push_scope(w);
            declare_owner(w, 0);
            declare_alias(w, 1, 0);
            let _ = store(w, &assign(0, 1));
            assert_eq!(
                pending(w),
                vec![LocalId::new(0)],
                "a name rebound to its own storage still emits its release",
            );
        });
    }

    /// `p = q` over strong `Shared<T>` names: the scope entry releases `p`'s
    /// final value, so a reassignment must not take it off the stack.
    #[test]
    fn test_reassignment_of_a_strong_shared_target_keeps_its_scope_entry() {
        with_walker(|w| {
            push_scope(w);
            declare_owner(w, 0);
            declare_owner(w, 2);
            let shared = HirType::HeapShared(Box::new(HirType::I32));
            w.local_tys.insert(LocalId::new(0), shared.clone());
            w.local_tys.insert(LocalId::new(2), shared);
            let _ = store(w, &assign(0, 2));
            assert_eq!(
                pending(w),
                vec![LocalId::new(0), LocalId::new(2)],
                "a Shared target keeps the entry that releases its final value",
            );
        });
    }

    /// The inheritor's block has already closed. Its release is owed at *that*
    /// block's exit, which is behind us, so registering it anywhere would emit
    /// a free on a path that never declared the binding. Declined — the buffer
    /// leaks — and no scope-imbalance diagnostic is raised, because nothing
    /// about the walk drifted.
    #[test]
    fn test_inherited_release_is_declined_when_the_successors_block_has_closed() {
        let errors = with_walker(|w| {
            push_scope(w);
            declare_owner(w, 0);
            push_scope(w);
            declare_alias(w, 1, 0);
            w.exits.close().expect("the inner block closes");
            declare_owner(w, 2);
            let _ = store(w, &assign(0, 2));
            assert_eq!(
                pending(w),
                vec![LocalId::new(0)],
                "a closed block cannot be given a release to emit",
            );
        });
        assert!(
            errors.is_empty(),
            "declining a closed block is a decision, not a walk imbalance"
        );
    }

    /// A tail-position store to a name declared in that same block moves the
    /// name like a statement does: the target takes the release of what it
    /// joined, and the source, which the result hoist keeps alive, owes none.
    /// Leaving both names their own release would free the joined buffer
    /// through the target in the shape of the buffer it left.
    #[test]
    fn test_tail_store_to_a_target_of_the_same_block_passes_it_the_release() {
        with_walker(|w| {
            push_scope(w);
            declare_owner(w, 0);
            declare_owner(w, 2);
            let _ = store(w, &assign(0, 2));
            assert_eq!(
                pending(w),
                vec![LocalId::new(0)],
                "the target releases what it joined, once",
            );
        });
    }

    /// The converse: a target from an enclosing block is moved by the tail's
    /// store, because nothing in the inner block can decide that outer release.
    #[test]
    fn test_tail_defuse_moves_a_target_declared_in_an_enclosing_block() {
        with_walker(|w| {
            push_scope(w);
            declare_owner(w, 0);
            push_scope(w);
            declare_owner(w, 2);
            let _ = store(w, &assign(0, 2));
            assert_eq!(
                pending(w),
                vec![LocalId::new(0)],
                "the outer target outlives the inner source, so the release passes to it",
            );
        });
    }

    /// A local whose release is filed elsewhere (consumed by an `own ↔ Shared`
    /// transition) must not get a second release from the reclaim, or the
    /// consumed storage is freed twice.
    #[test]
    fn test_reclaim_is_refused_for_a_local_whose_release_is_filed_elsewhere() {
        with_walker(|w| {
            push_scope(w);
            declare_owner(w, 0);
            w.local_tys.insert(LocalId::new(0), owned_buffer());
            w.reclaim_locals.insert(LocalId::new(0));
            let displaced = w
                .releases
                .withhold(Backed::Local(LocalId::new(0)), Withheld::TransitionConsumed);
            w.honour(displaced);
            let mut out = Vec::new();
            w.reclaim_reassigned_local(&assign(0, 2), Span::new(0, 1), &mut out);
            assert!(
                out.is_empty(),
                "a release filed elsewhere is not the reclaim's to emit"
            );
        });
    }

    /// The flow-sensitive site set alone enables the reclaim: the floor names
    /// nothing here, so this store is reclaimed only because the flow analysis
    /// proved its displaced value unique.
    #[test]
    fn test_reclaim_fires_for_a_store_the_flow_analysis_proved_unique() {
        with_walker(|w| {
            push_scope(w);
            declare_owner(w, 0);
            w.local_tys.insert(LocalId::new(0), owned_buffer());
            w.reclaim_flow_sites.insert(HirNodeId::new(200));
            let mut out = Vec::new();
            w.reclaim_reassigned_local(&assign(0, 2), Span::new(0, 1), &mut out);
            assert_eq!(
                out.len(),
                1,
                "a flow-proved store emits exactly one reclaim"
            );
        });
    }

    /// A store already handed on to a successor name has its reclaim stood
    /// down: the successor's release is the one that frees the buffer, and a
    /// reclaim here would free it again.
    #[test]
    fn test_reclaim_stands_down_for_a_store_already_handed_on_to_a_successor() {
        with_walker(|w| {
            push_scope(w);
            declare_owner(w, 0);
            w.local_tys.insert(LocalId::new(0), owned_buffer());
            w.reclaim_locals.insert(LocalId::new(0));
            w.handed_on.insert(HirNodeId::new(200));
            let mut out = Vec::new();
            w.reclaim_reassigned_local(&assign(0, 2), Span::new(0, 1), &mut out);
            assert!(
                out.is_empty(),
                "a store the successor releases must not also be reclaimed"
            );
        });
    }

    /// Open a loop body in which `t` is declared as a second name of `a`.
    fn declare_alias_in_a_loop_body(w: &mut Walker<'_>, slot: u32, of: u32) {
        w.exits.enter_loop();
        push_scope(w);
        declare_alias(w, slot, of);
    }

    /// `for (..) { let t = a; a = b; }` — from the second turn `t` reads the
    /// buffer `a` and `b` share, so a release given to it would free `b`'s.
    #[test]
    fn test_name_declared_in_a_loop_body_inherits_nothing_from_a_lent_target() {
        with_walker(|w| {
            push_scope(w);
            declare_owner(w, 0);
            declare_owner(w, 1);
            declare_alias_in_a_loop_body(w, 2, 0);
            w.reclaim_locals.insert(LocalId::new(0));
            let released = store(w, &assign(0, 1));
            assert_eq!(pending(w), vec![LocalId::new(1)], "`b` alone releases");
            assert!(released.is_empty(), "`t` still reads the displaced buffer");
        });
    }

    /// `for (..) { let t = a; let n = new T[..]; a = n; }` — the target leaves
    /// the store owning its value alone, so each turn starts as the first did
    /// and `t` releases the buffer it took over.
    #[test]
    fn test_name_declared_in_a_loop_body_inherits_when_the_target_owns_its_new_value() {
        with_walker(|w| {
            push_scope(w);
            declare_owner(w, 0);
            declare_alias_in_a_loop_body(w, 2, 0);
            declare_owner(w, 1);
            let _ = store(w, &assign(0, 1));
            assert_eq!(
                pending(w),
                vec![LocalId::new(0), LocalId::new(2)],
                "the target takes the release of what it joined, `t` that of what it left",
            );
        });
    }

    /// Outside a loop the block runs once: the name inherits.
    #[test]
    fn test_name_declared_in_a_branch_inherits_from_a_lent_target() {
        with_walker(|w| {
            push_scope(w);
            declare_owner(w, 0);
            declare_owner(w, 1);
            push_scope(w);
            declare_alias(w, 2, 0);
            let _ = store(w, &assign(0, 1));
            assert_eq!(pending(w), vec![LocalId::new(1), LocalId::new(2)]);
        });
    }

    /// `let c = a; for (..) { a = b; }` — a second name declared before the loop
    /// is bound once, and releases the first buffer once.
    #[test]
    fn test_name_declared_before_the_loop_inherits_from_a_store_inside_it() {
        with_walker(|w| {
            push_scope(w);
            declare_owner(w, 0);
            declare_owner(w, 1);
            declare_alias(w, 2, 0);
            w.exits.enter_loop();
            push_scope(w);
            let _ = store(w, &assign(0, 1));
            assert_eq!(pending(w), vec![LocalId::new(1), LocalId::new(2)]);
        });
    }
}
