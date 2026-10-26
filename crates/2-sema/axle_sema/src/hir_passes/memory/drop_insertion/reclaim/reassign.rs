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

use axle_diagnostics::Span;
use axle_hir::visitor::HirVisit;
use axle_hir::{HirExpr, HirExprKind, HirLValue, HirStmt, HirType, LocalId};

use crate::hir_passes::memory::drop_insertion::ledger::release::{Backed, Withheld};
use crate::hir_passes::memory::drop_insertion::ledger::scope::ScopeSerial;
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
    /// So the release does not travel with the name. Three outcomes, each one
    /// the ledger's report rather than a case this function recognises:
    ///
    /// * the moved name held the old backing's release and another name still
    ///   reaches it — the release passes to that name
    ///   ([`Repointed::successor`]) and is registered in **its** declaring
    ///   block, which is where it is owed and nowhere else;
    /// * no name reaches the old backing any more
    ///   ([`Repointed::abandoned`]) — nothing can emit its release, and the
    ///   buffer leaks unless `local_reclaim` proves the overwrite safe to
    ///   reclaim before the store;
    /// * the name was rebound to storage it already reached — a machine no-op,
    ///   and the ledger is left exactly as it was.
    ///
    /// In every case the moved name stops emitting: it no longer holds the
    /// release it left behind, and it does not take over the one it joined
    /// (the backing it joins keeps its own releaser, its plan and its origin).
    ///
    /// A strong `Shared<T>` / `Nullable<Shared<T>>` target is skipped before the
    /// ledger is asked: it files no release, and its scope entry releases the
    /// *final* value of the name, which a reassignment does not change. Dropping
    /// that entry would leak the last value the name holds.
    ///
    /// [`ReleaseLedger::alias`]: axle_sema_kernel::ownership::ReleaseLedger::alias
    /// [`ReleaseLedger::repoint`]: axle_sema_kernel::ownership::ReleaseLedger::repoint
    pub(in super::super) fn defuse_realiased_assigns(&mut self, e: &HirExpr) {
        self.defuse_assigns(e, None)
    }

    /// [`Self::defuse_realiased_assigns`] for a store sitting in a block's
    /// **result** rather than among its statements — `if (cond) { a = c; }`
    /// parks its only statement there, and nothing else would ever reach it.
    ///
    /// `owned_by` names that block, and a target declared *in* it is left
    /// alone. Such a binding's release is one this block is about to hoist its
    /// result past, and the escape reading in `hoist_result_past_decs` is what
    /// decides whether it survives — the value being yielded is the storage
    /// the store just produced, so it leaves the block with it. Moving the
    /// name in the ledger there would take it off a release that reading is
    /// relying on it to hold, and both buffers would go unreleased. A target
    /// from an enclosing block is the opposite case: this block's tail cannot
    /// decide anything about an enclosing block's releases, so the move is
    /// exactly what is owed.
    pub(in super::super) fn defuse_tail_realiased_assigns(
        &mut self,
        e: &HirExpr,
        owned_by: ScopeSerial,
    ) {
        self.defuse_assigns(e, Some(owned_by))
    }

    fn defuse_assigns(&mut self, e: &HirExpr, skip_declared_in: Option<ScopeSerial>) {
        let mut collector = AssignPairs::default();
        collector.visit_expr(e);
        for pair in collector.pairs {
            let (target, src) = (pair.target, pair.src);
            if src == target {
                continue;
            }
            if skip_declared_in.is_some()
                && self.decl_scope.get(&target).copied() == skip_declared_in
            {
                continue;
            }
            if self
                .local_tys
                .get(&target)
                .is_some_and(HirType::is_strong_refcounted)
            {
                continue;
            }
            let by_hand = self
                .releases
                .withheld_reason_against(&Backed::Local(target))
                .copied();
            let moved = self
                .releases
                .repoint(Backed::Local(target), Backed::Local(src));
            if moved.left == moved.joined {
                continue;
            }
            // The scope stack is a second structure: a name left on it is
            // emitted whatever the ledger decided. `target` is off both
            // backings' filings, so its entry would free storage this name no
            // longer holds (a no-op when it never did).
            self.drop_scope_entry(target);
            if let Some(Backed::Local(next)) = moved.successor {
                if self.inherit_release(next) {
                    // The buffer this store leaves behind now has a releaser,
                    // so the reclaim must not also free it — see
                    // `reclaim_reassigned_local`.
                    self.handed_on.insert(pair.at);
                }
            }
            if let Some(reason) = by_hand {
                self.carry_withholding(target, reason);
            }
        }
    }

    /// A release written against `target` elsewhere in this body — a `free(a)`,
    /// a move into a callee, an `own ↔ Shared` transition — releases whatever
    /// `target` holds when it runs. After a reassignment that is the storage it
    /// just joined, so the withholding travels with the **name**.
    ///
    /// Against the *name*, not against the backing it reaches: `let b = a`
    /// puts two names on one storage, so a `free(b)` withholds that backing and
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
    fn carry_withholding(&mut self, target: LocalId, reason: Withheld) {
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
    fn inherit_release(&mut self, next: LocalId) -> bool {
        let Some(serial) = self.decl_scope.get(&next).copied() else {
            return false;
        };
        if !self.scope_is_open(serial) {
            return false;
        }
        self.register_cleanup_in(next, serial);
        true
    }

    /// Prepend the old-value cleanup before an eligible owned-local
    /// reassignment `s = V` (a top-level `Expression` assign to a
    /// `Local` target in the [`Walker::reclaim_locals`] set). The cleanup
    /// is `mk_dec_stmt(s)` — the identical origin-aware shape scope-exit
    /// uses — so the superseded buffer is freed with the same
    /// `DropArray`/`FreeArray`/`DropOwnedObject` its final value gets. It runs
    /// immediately before the store (`out` is flushed in execution order, the
    /// reclaim first).
    ///
    /// Being the single owner is not enough to make the reclaim safe: the
    /// binding may hold a buffer it no longer owns because the author already
    /// released it. `free(s); s = <new>;` reclaims a block that went back to
    /// the allocator on the line before — a double free, and the shape every
    /// hand-rolled `resize()` is written in. So the same
    /// [`Walker::released_elsewhere`] question the scope-exit registration
    /// asks is asked here.
    ///
    /// It is flow-insensitive, and the direction it errs in is the one to
    /// state: a binding freed *anywhere* in the body loses the reclaim at
    /// *every* reassignment, so `s = a; free(s);` written in that order leaks
    /// `a` instead of double-freeing it.
    ///
    /// The other name for the same buffer is the second refusal. When a name
    /// still reaches the superseded storage, `defuse_realiased_assigns` hands
    /// that name the release and records the store in
    /// [`Walker::handed_on`] — and this reclaim stands down, because the two
    /// are answers to one question. Reclaiming anyway would free the buffer
    /// twice, and would free it *early*: the surviving name reads it below the
    /// store, so the free at the store is a use-after-free before it is a
    /// double one.
    pub(in super::super) fn reclaim_reassigned_local(
        &mut self,
        e: &HirExpr,
        span: Span,
        out: &mut Vec<HirStmt>,
    ) {
        if let HirExprKind::Assign(a) = &e.kind {
            if let HirLValue::Local(local) = &a.target {
                // The flow-insensitive floor (`reclaim_locals`) OR the
                // flow-sensitive per-store refinement (`reclaim_flow_sites`,
                // keyed by this assignment's id). Either fires one reclaim.
                // A string accumulator is released after its store instead
                // (`string_reclaim`): the store may read the value it replaces.
                let eligible = (self.reclaim_locals.contains(local)
                    || self.reclaim_flow_sites.contains(&e.id))
                    && !self.string_accumulators.contains(*local);
                if eligible && !self.released_elsewhere(*local) && !self.handed_on.contains(&e.id) {
                    let dec = self.mk_dec_stmt(*local, span);
                    out.push(dec);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir::{HirExpr, HirExprKind, HirLValue, HirNodeId, HirType, LocalId};

    use axle_sema_kernel::ownership::Origin;

    use super::ScopeSerial;
    use crate::hir_passes::memory::drop_insertion::ledger::release::{Backed, ReleasePlan};
    use crate::hir_passes::memory::drop_insertion::ledger::scope::CleanupScope;
    use crate::hir_passes::memory::drop_insertion::test_support::{local_operand, with_walker};
    use crate::hir_passes::memory::drop_insertion::walk::walker::Walker;

    /// A reassignment `a = c`, the shape `defuse_realiased_assigns` is handed.
    fn assign(target: u32, src: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(200 + target),
            Span::new(0, 1),
            HirType::Unit,
            HirExprKind::Assign(axle_hir::HirAssignExpr {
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
        w.releases.claim(name, ReleasePlan::ByType);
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

    fn push_scope(w: &mut Walker<'_>) -> ScopeSerial {
        let serial = w.next_scope_serial;
        w.scopes.push(CleanupScope {
            serial,
            entries: Vec::new(),
        });
        w.next_scope_serial = serial.next();
        serial
    }

    /// Every local the open scopes would release, innermost frame last.
    fn pending(w: &Walker<'_>) -> Vec<LocalId> {
        w.scopes.iter().flat_map(|s| s.releases()).collect()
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
            w.defuse_realiased_assigns(&assign(0, 2));
            assert_eq!(
                pending(w),
                vec![LocalId::new(2), LocalId::new(1)],
                "the moved name stops emitting and its release passes to the alias",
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
            w.defuse_realiased_assigns(&assign(0, 2));
            assert_eq!(
                pending(w),
                vec![LocalId::new(2)],
                "an abandoned backing has no name to emit its release",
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
            w.defuse_realiased_assigns(&assign(0, 1));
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
            w.defuse_realiased_assigns(&assign(0, 2));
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
            w.scopes.pop();
            declare_owner(w, 2);
            w.defuse_realiased_assigns(&assign(0, 2));
            assert_eq!(
                pending(w),
                vec![LocalId::new(2)],
                "a closed block cannot be given a release to emit",
            );
        });
        assert!(
            errors.is_empty(),
            "declining a closed block is a decision, not a walk imbalance"
        );
    }
}
