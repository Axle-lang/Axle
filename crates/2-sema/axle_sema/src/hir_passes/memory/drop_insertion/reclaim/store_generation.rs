//! A store into an owned local ends one generation of its value and starts the
//! next.
//!
//! `x = v` decides three things about the value `x` held, in this order:
//!
//! 1. **Who owns the old value.** When `x` is its sole owner at this store
//!    (the floor, or a flow site) the old value is released here, shaped by the
//!    plan its backing was filed under, so the release is built *before* the
//!    ledger moves `x` off that backing.
//! 2. **Where the new value's release lives.** A store from another local
//!    (`x = c`) puts both names on `c`'s backing. The release stays with `c`,
//!    unless `x` outlives `c`, both are filed the same way, and every path to
//!    `x`'s exit either runs the store or leaves `x` holding a value it owned
//!    alone: then it passes to `x`, because `c`'s block ends first and a
//!    release left there frees a buffer `x` still reads.
//! 3. **What nobody can prove.** Any other shape keeps leaking the old value
//!    and never releases a value twice.
//!
//! Entry: the store as sema left it, with the ledger and scope stack at the
//! walk position of the store. Exit: the ledger and the scope stack agree about
//! the new generation, and the release of the old one is in the statement list
//! (before the store when the new value is a name, after it from a snapshot
//! otherwise).

use axle_diagnostics::Span;
use axle_hir::{
    HirExpr, HirExprKind, HirLValue, HirNodeId, HirStmt, HirType, LocalId, NodeBuilder,
};

use axle_hir_facts::ownership::reclaim::is_fresh_owned_alloc;
use axle_sema_kernel::ownership::decide::LeakReason;
use axle_sema_kernel::ownership::Repointed;

use super::alias_handoff::AliasHandoff;
use super::joined_displaced::AfterTasks;
use super::value_reads::value_reads_local;
use crate::hir_passes::memory::drop_insertion::decision::facts::{
    displaced_handed_on_site, displaced_leaked_site, displaced_released_site, DisplacedLeft,
    DisplacedLocal,
};
use crate::hir_passes::memory::drop_insertion::ledger::release::{Backed, Withheld};
use crate::hir_passes::memory::drop_insertion::program::collectors::AssignedName;
use crate::hir_passes::memory::drop_insertion::walk::site_decision::DisplacedStore;
use crate::hir_passes::memory::drop_insertion::walk::walker::Walker;

/// What became of the buffer a store displaced, once the ledger moved the name.
#[must_use]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(in super::super) enum DisplacedBacking {
    /// A name that still reaches it inherited its release: the store must not
    /// release it as well.
    HandedOn,
    /// No name reaches it, or the name did not move: whatever releases it is
    /// the store.
    Abandoned,
}

/// Where a store sits, which decides whether it runs whenever its target's
/// block runs past it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(in super::super) enum StoreSite {
    /// A statement, or a block's tail: it runs each time control reaches it.
    Statement,
    /// Inside a larger expression, possibly under one arm of it.
    Nested,
}

/// Whether a store moves the release of the value it stores.
#[must_use]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ReleaseTransfer {
    /// The release passes to the name stored into.
    Passes,
    /// The source keeps the release, and the target is an alias of it.
    Stays,
}

/// What the ledger says about `target = src` before the name moves: the plan
/// `target` holds is the one it is about to leave.
#[derive(Clone, Copy, Debug)]
struct TransferEvidence {
    /// Filed and typed alike, `src` holding its own release, nothing withheld,
    /// and `target` declared in a block that encloses `src`'s.
    alike: bool,
    /// The store is a statement of `target`'s own block, so no path reaches
    /// `target`'s exit around it.
    on_every_path: bool,
    /// `target` held the release of the backing it leaves.
    target_held: bool,
}

impl TransferEvidence {
    /// The verdict, once the ledger has said what the store did to the backing
    /// `target` left.
    ///
    /// A store some path skips is safe to pass the release through only when
    /// `target` owned its old value alone: on the skipping path its exit then
    /// releases that value, which nobody else does. A value another name still
    /// reaches is handed to that name on every path, so the skipping path
    /// would release it twice.
    fn verdict(self, moved: &Repointed<Backed>) -> ReleaseTransfer {
        let skipping_path_is_safe = self.target_held && moved.abandoned.is_some();
        if self.alike && (self.on_every_path || skipping_path_is_safe) {
            ReleaseTransfer::Passes
        } else {
            ReleaseTransfer::Stays
        }
    }
}

impl Walker<'_> {
    /// Release the value a store into an owned local displaces, then move the
    /// name in the ledger when the new value is another local.
    ///
    /// The release is built before the move: its shape is read from the plan
    /// the ledger holds for `x`, which after the move is the plan of the
    /// storage `x` just joined.
    ///
    /// Where it runs depends on what computes the new value. A value that is a
    /// read of a name cannot raise and cannot read what it displaces, so the
    /// release goes ahead of the store. Any other value can do both, so the old
    /// value is copied into a temp first and the release follows the store
    /// (`let old = x; x = v; release(old)`), the order a displaced field is
    /// released in: `v` sees a live buffer, and a `v` that raises leaves `x`
    /// holding what it held for scope exit to release once.
    pub(in super::super) fn reclaim_reassigned_local(
        &mut self,
        e: &HirExpr,
        span: Span,
        out: &mut Vec<HirStmt>,
    ) {
        let HirExprKind::Assign(assign) = &e.kind else {
            return;
        };
        let local = match &assign.target {
            HirLValue::Local(local) => local,
            // A parameter left on the caller's name, or a place behind a
            // pointer: no name here is proven to own what the store displaces.
            HirLValue::Param(_) | HirLValue::Deref(_) => {
                let facts = displaced_leaked_site(LeakReason::DisplacedOwnerUnproven);
                self.file_displaced_store(DisplacedStore::of(e), &facts);
                return;
            }
            HirLValue::Field { .. } | HirLValue::Index { .. } | HirLValue::Error => return,
        };
        // A flagged name's store is settled by `flagged_store`: the value it
        // displaces may have left on some paths, which only the flag tells.
        let flagged = self.flag_of(*local).is_some();
        if flagged
            || self.handed_on.contains(&e.id)
            || self.drop_flags.join_source(*local).is_some()
        {
            return;
        }
        if self.string_accumulators.contains(*local) {
            self.release_accumulator_displaced(e, *local, span, out);
            return;
        }
        let unreleased = DisplacedLocal {
            alone: self.holds_its_value_alone(*local),
            survives: self.new_value_survives_the_release(&assign.value, *local),
        };
        let released_here =
            self.displaced_value_is_released_here(*local, e.id) && unreleased.survives;
        if !released_here {
            let filed = self.release_displaced_after_tasks(*local, &assign.value, span, out);
            if filed == AfterTasks::Filed {
                self.file_displaced_store(DisplacedStore::of(e), &displaced_handed_on_site());
                return;
            }
        }
        let source = assign.value.peel_to_local();
        if !released_here && source.is_none() {
            let handoff = self.hand_displaced_to_alias(*local, &assign.value);
            if handoff == AliasHandoff::HandedOn {
                self.file_displaced_store(DisplacedStore::of(e), &displaced_handed_on_site());
                return;
            }
        }
        let release = match (released_here, source) {
            (false, _) => None,
            (true, Some(_)) => Some(self.mk_dec_stmt(*local, span)),
            (true, None) => Some(self.release_over_snapshot(*local, span, out)),
        };
        let handoff = match source {
            Some(src) => {
                let pair = AssignedName {
                    at: e.id,
                    target: *local,
                    src,
                };
                self.rebind_stored_name(pair, StoreSite::Statement)
            }
            None => DisplacedBacking::Abandoned,
        };
        let (DisplacedBacking::Abandoned, Some(release)) = (handoff, release) else {
            let facts = match handoff {
                DisplacedBacking::HandedOn => Some(displaced_handed_on_site()),
                // A flagged name's store is settled by `flagged_store`.
                DisplacedBacking::Abandoned => match self.flag_of(*local) {
                    Some(_) => None,
                    None => Some(DisplacedLeft::of_local(unreleased).facts()),
                },
            };
            if let Some(facts) = facts {
                self.file_displaced_store(DisplacedStore::of(e), &facts);
            }
            return;
        };
        self.file_displaced_store(DisplacedStore::of(e), &displaced_released_site());
        match source {
            Some(_) => out.push(release),
            None => self.store_epilogue.push(release),
        }
    }

    /// `s = v` on a string accumulator: `let old = s; s = v; release(old)`.
    ///
    /// The accumulator scan is the proof the floor and the flow sites give any
    /// other local: every value `s` holds is a buffer of its own and every read
    /// copies it, so the store is its sole owner. The release follows the store
    /// because `v` may read `s` (`s = s + x`).
    fn release_accumulator_displaced(
        &mut self,
        store: &HirExpr,
        local: LocalId,
        span: Span,
        out: &mut Vec<HirStmt>,
    ) {
        let release = self.release_over_snapshot(local, span, out);
        self.file_displaced_store(DisplacedStore::of(store), &displaced_released_site());
        self.store_epilogue.push(release);
    }

    /// `true` when `local` is the sole owner of the value a store displaces and
    /// nothing else releases it: the floor, or a flow site, on a binding that
    /// is not an alias of somebody else's release.
    ///
    /// A flow site also clears a name withheld only because its value moves
    /// out later: the site proves the displaced value reached no escape, the
    /// move among them, so it is still this name's alone.
    fn displaced_value_is_released_here(&self, local: LocalId, store: HirNodeId) -> bool {
        if self.reclaim_locals.contains(&local) {
            return self.holds_its_value_alone(local);
        }
        self.reclaim_flow_sites.contains(&store)
            && (self.holds_its_value_alone(local) || self.withheld_only_for_its_departure(local))
    }

    /// `true` when the one reason no release is filed for `local` is that its
    /// value moves out later, and no other name holds that value.
    fn withheld_only_for_its_departure(&self, local: LocalId) -> bool {
        let name = Backed::Local(local);
        let moves_out = matches!(
            self.releases.withheld_reason(&name),
            Some(Withheld::MovedOut)
        );
        let unshared = self
            .releases
            .holder(&name)
            .is_none_or(|holder| *holder == name);
        moves_out && unshared && !self.string_accumulators.contains(local)
    }

    /// `true` when no other release reaches the value `local` holds: it is not
    /// a string accumulator, nothing frees it by hand, and the ledger files it
    /// under `local` or under no name yet.
    pub(super) fn holds_its_value_alone(&self, local: LocalId) -> bool {
        let name = Backed::Local(local);
        let holds_or_is_unfiled = self
            .releases
            .holder(&name)
            .is_none_or(|holder| *holder == name);
        !self.string_accumulators.contains(local)
            && !self.released_elsewhere(local)
            && holds_or_is_unfiled
    }

    /// `x = f(x)`: a new value that reads the one it displaces is released
    /// after the store, so it must be one the release leaves alone. Only an
    /// allocation or a call handing its result over qualifies: a call that may
    /// return its argument would be released as the value it just produced.
    pub(in super::super) fn new_value_survives_the_release(
        &self,
        value: &HirExpr,
        local: LocalId,
    ) -> bool {
        !value_reads_local(value, local)
            || is_fresh_owned_alloc(value)
            || self.call_returns_fresh_owned(Some(value))
    }

    /// Copy the value `local` holds into a temp, pushed to `out` ahead of the
    /// store, and build the release of that copy shaped by `local`'s plan.
    pub(in super::super) fn release_over_snapshot(
        &mut self,
        local: LocalId,
        span: Span,
        out: &mut Vec<HirStmt>,
    ) -> HirStmt {
        let Some(ty) = self.local_tys.get(&local).cloned() else {
            return self.mk_dec_stmt(local, span);
        };
        let held = self.build_expr(span, ty, HirExprKind::Local(local));
        let snapshot = self.snapshot_into_temp(held, span, out);
        self.mk_dec_stmt_over(local, snapshot, span)
    }

    /// Move the name a store rebinds onto the backing it now reaches, and say
    /// what became of the buffer it left.
    pub(in super::super) fn rebind_stored_name(
        &mut self,
        pair: AssignedName,
        site: StoreSite,
    ) -> DisplacedBacking {
        let (target, src) = (pair.target, pair.src);
        let strong = self
            .local_tys
            .get(&target)
            .is_some_and(HirType::is_strong_refcounted);
        if src == target || strong {
            return DisplacedBacking::Abandoned;
        }
        let by_hand = self
            .releases
            .withheld_reason_against(&Backed::Local(target))
            .copied();
        let evidence = self.transfer_evidence(target, src, site);
        let moved = self
            .releases
            .repoint(Backed::Local(target), Backed::Local(src));
        if moved.left == moved.joined {
            return DisplacedBacking::Abandoned;
        }
        match evidence.verdict(&moved) {
            ReleaseTransfer::Passes => self.pass_release_to(target, src),
            // The scope stack is a second structure: a name left on it is
            // emitted whatever the ledger decided. `target` is off both
            // backings' filings, so its entry would free storage this name no
            // longer holds (a no-op when it never did).
            ReleaseTransfer::Stays => self.drop_scope_entry(target),
        }
        let mut handoff = DisplacedBacking::Abandoned;
        if let Some(Backed::Local(next)) = moved.successor {
            if self.inherit_release(next) {
                // The buffer this store leaves behind now has a releaser, so the
                // reclaim must not also free it.
                self.handed_on.insert(pair.at);
                handoff = DisplacedBacking::HandedOn;
            }
        }
        if let Some(reason) = by_hand {
            self.carry_withholding(target, reason);
        }
        handoff
    }

    /// What decides whether the release of `src`'s storage passes to `target`
    /// with the store, read before the name moves.
    ///
    /// Alike, because the release `target` emits at its scope exit is shaped by
    /// its own type and the plan of the backing it reaches; a different class or
    /// a different tier would free the value the wrong way. The walk visits a
    /// loop body or a branch once, so where the store sits says whether one
    /// static verdict holds on every path ([`TransferEvidence::verdict`]).
    fn transfer_evidence(
        &self,
        target: LocalId,
        src: LocalId,
        site: StoreSite,
    ) -> TransferEvidence {
        let (target_name, src_name) = (Backed::Local(target), Backed::Local(src));
        let same_plan = match (
            self.releases.plan(&target_name),
            self.releases.plan(&src_name),
        ) {
            (Some(held), Some(joined)) => held == joined,
            (None, _) | (_, None) => false,
        };
        let same_type = self.local_tys.get(&target) == self.local_tys.get(&src);
        let src_holds = self.releases.holder(&src_name) == Some(&src_name);
        let withheld =
            self.releases.is_withheld(&target_name) || self.releases.is_withheld(&src_name);
        let target_scope = self.decl_scope.get(&target).copied();
        let outlives = match (target_scope, self.decl_scope.get(&src)) {
            (Some(outer), Some(inner)) => self.exits.encloses(outer, *inner),
            (None, _) | (_, None) => false,
        };
        let on_every_path = match site {
            StoreSite::Statement => target_scope == Some(self.current_scope()),
            StoreSite::Nested => false,
        };
        TransferEvidence {
            alike: same_plan && same_type && src_holds && !withheld && outlives,
            on_every_path,
            target_held: self.releases.holder(&target_name) == Some(&target_name),
        }
    }

    /// `target` now holds the release of the backing it joined: `src`'s filing
    /// and scope entry are retired, and `target` files and registers its own in
    /// the block it was declared in.
    fn pass_release_to(&mut self, target: LocalId, src: LocalId) {
        let (target_name, src_name) = (Backed::Local(target), Backed::Local(src));
        let plan = self.releases.plan(&src_name).cloned();
        let _ = self.releases.withdraw(&src_name);
        self.drop_scope_entry(src);
        let Some(plan) = plan else {
            return;
        };
        if !self.releases.claim(target_name, plan).is_granted() {
            return;
        }
        let owes_entry = self
            .exits
            .entries()
            .any(|entry| entry.released_local() == Some(target));
        let Some(serial) = self.decl_scope.get(&target).copied() else {
            return;
        };
        if !owes_entry {
            self.register_cleanup_in(target, serial);
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir::{
        HirExpr, HirExprKind, HirLValue, HirNodeId, HirStmt, HirStmtKind, HirType, LocalId,
    };

    use axle_sema_kernel::ownership::decide::ReleaseOwner;
    use axle_sema_kernel::ownership::Origin;

    use super::{DisplacedBacking, StoreSite};
    use crate::hir_analyses::alloc_routing::ArrayBufferDrop;
    use crate::hir_passes::memory::drop_insertion::ledger::release::{Backed, ReleasePlan};
    use crate::hir_passes::memory::drop_insertion::ledger::scope::{CleanupEntry, ScopeSerial};
    use crate::hir_passes::memory::drop_insertion::program::collectors::AssignedName;
    use crate::hir_passes::memory::drop_insertion::reclaim::string_reclaim::StringAccumulators;
    use crate::hir_passes::memory::drop_insertion::test_support::{
        local_operand, owned_buffer, with_walker,
    };
    use crate::hir_passes::memory::drop_insertion::walk::walker::Walker;

    /// The slot of the local a store writes in these fixtures.
    const TARGET: u32 = 0;
    /// The slot of the local a store reads in these fixtures.
    const SOURCE: u32 = 2;
    /// The id of the store expression the flow analysis would name.
    const STORE: u32 = 200;
    /// The slot of a second name on the target's first value (`let b = a`).
    const ALIAS: u32 = 1;

    fn store_of(value: HirExpr) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(STORE),
            Span::new(0, 1),
            axle_hir::HirType::Unit,
            HirExprKind::Assign(axle_hir::HirAssignExpr {
                target: HirLValue::Local(LocalId::new(TARGET)),
                value: Box::new(value),
            }),
        )
    }

    fn null_value() -> HirExpr {
        HirExpr::new(
            HirNodeId::new(300),
            Span::new(0, 1),
            owned_buffer(),
            HirExprKind::NullLiteral,
        )
    }

    /// A buffer plan with a header on the libc tier, the shape `new T[n]` files.
    fn buffer_plan() -> ReleasePlan {
        ReleasePlan::Buffer(ArrayBufferDrop {
            has_header: true,
            huge_size: None,
        })
    }

    /// Declare a binding the way the declaration path does: a granted claim, a
    /// scope entry in the innermost block, and the block recorded.
    fn declare(w: &mut Walker<'_>, slot: u32, plan: ReleasePlan) {
        let name = Backed::Local(LocalId::new(slot));
        w.releases.originate(name, Origin::Acquired);
        assert!(w.releases.claim(name, plan).is_granted());
        w.register_cleanup(LocalId::new(slot));
        w.decl_scope.insert(LocalId::new(slot), w.current_scope());
        w.local_tys.insert(LocalId::new(slot), owned_buffer());
    }

    /// Seed `let b = a`: a second name on `of`'s storage, owing nothing.
    fn declare_alias(w: &mut Walker<'_>, slot: u32, of: u32) {
        let displaced = w.releases.alias(
            Backed::Local(LocalId::new(slot)),
            Backed::Local(LocalId::new(of)),
        );
        w.honour(displaced);
        w.decl_scope.insert(LocalId::new(slot), w.current_scope());
        w.local_tys.insert(LocalId::new(slot), owned_buffer());
    }

    fn pending(w: &Walker<'_>) -> Vec<LocalId> {
        w.exits
            .entries()
            .filter_map(CleanupEntry::released_local)
            .collect()
    }

    fn open_scope(w: &mut Walker<'_>) -> ScopeSerial {
        w.exits.open().expect("a serial is available")
    }

    fn run_store(w: &mut Walker<'_>, value: HirExpr) -> Vec<HirStmt> {
        let mut out = Vec::new();
        w.reclaim_reassigned_local(&store_of(value), Span::new(0, 1), &mut out);
        out
    }

    /// The displaced value is released with the plan it was filed under. The
    /// move reads the plan of the storage the name joins, so a release built
    /// after it would take the other storage's shape.
    #[test]
    fn test_displaced_value_is_released_in_the_shape_it_was_filed_under() {
        with_walker(|w| {
            open_scope(w);
            declare(w, TARGET, buffer_plan());
            declare(w, SOURCE, ReleasePlan::ByType);
            w.reclaim_flow_sites.insert(HirNodeId::new(STORE));
            let out = run_store(w, local_operand(SOURCE));
            assert_eq!(out.len(), 1, "one release for the one displaced value");
            assert!(
                matches!(out[0].kind, HirStmtKind::DropArray { .. }),
                "the buffer plan says `DropArray`: {:?}",
                out[0].kind
            );
        });
    }

    /// Same block, same plan, same type: the release passes to the target and
    /// the source stops emitting.
    #[test]
    fn test_store_from_a_local_of_the_same_block_passes_the_release_to_the_target() {
        with_walker(|w| {
            open_scope(w);
            declare(w, TARGET, buffer_plan());
            declare(w, SOURCE, buffer_plan());
            let _ = run_store(w, local_operand(SOURCE));
            assert_eq!(pending(w), vec![LocalId::new(TARGET)]);
            let target = Backed::Local(LocalId::new(TARGET));
            assert_eq!(w.releases.holder(&target), Some(&target));
        });
    }

    /// The grow-loop shape: the source lives in an inner block that closes
    /// first. A release left on it frees the buffer the target still reads.
    #[test]
    fn test_store_from_an_inner_block_local_moves_the_release_out_of_that_block() {
        with_walker(|w| {
            open_scope(w);
            declare(w, TARGET, buffer_plan());
            open_scope(w);
            declare(w, SOURCE, buffer_plan());
            let _ = run_store(w, local_operand(SOURCE));
            let inner = w
                .exits
                .innermost_entries()
                .expect("the inner block is open");
            assert!(inner.is_empty(), "the inner block must not release it");
            assert_eq!(pending(w), vec![LocalId::new(TARGET)]);
        });
    }

    /// Control: the target is the inner name, so it dies first and the source
    /// keeps the release. Passing it inwards would free the buffer early.
    #[test]
    fn test_store_into_an_inner_block_local_leaves_the_release_with_the_source() {
        with_walker(|w| {
            open_scope(w);
            declare(w, SOURCE, buffer_plan());
            open_scope(w);
            declare(w, TARGET, buffer_plan());
            let _ = run_store(w, local_operand(SOURCE));
            assert_eq!(pending(w), vec![LocalId::new(SOURCE)]);
        });
    }

    /// Plans that differ keep the release where it was: the target's own exit
    /// would free the joined storage in the wrong shape.
    #[test]
    fn test_store_between_differently_filed_locals_keeps_the_source_release() {
        with_walker(|w| {
            open_scope(w);
            declare(w, TARGET, buffer_plan());
            open_scope(w);
            declare(w, SOURCE, ReleasePlan::ByType);
            let _ = run_store(w, local_operand(SOURCE));
            let source = Backed::Local(LocalId::new(SOURCE));
            assert_eq!(w.releases.holder(&source), Some(&source));
            assert_eq!(pending(w), vec![LocalId::new(SOURCE)]);
        });
    }

    /// A name that is only an alias of another name's release owes the
    /// displaced value nothing, even when a flow site says it is unique.
    #[test]
    fn test_displaced_value_is_not_released_by_a_name_that_does_not_hold_it() {
        with_walker(|w| {
            open_scope(w);
            declare(w, SOURCE, buffer_plan());
            let displaced = w.releases.alias(
                Backed::Local(LocalId::new(TARGET)),
                Backed::Local(LocalId::new(SOURCE)),
            );
            w.honour(displaced);
            w.local_tys.insert(LocalId::new(TARGET), owned_buffer());
            w.reclaim_flow_sites.insert(HirNodeId::new(STORE));
            let out = run_store(w, null_value());
            assert!(out.is_empty(), "the holder releases it: {out:?}");
        });
    }

    /// Control for the guard above: the holder itself does release.
    #[test]
    fn test_displaced_value_is_released_by_the_name_that_holds_it() {
        with_walker(|w| {
            open_scope(w);
            declare(w, TARGET, buffer_plan());
            w.reclaim_flow_sites.insert(HirNodeId::new(STORE));
            let _ = run_store(w, null_value());
            assert_eq!(w.store_epilogue.len(), 1);
        });
    }

    /// A value computed by code that can run is evaluated against the old
    /// value, so the old value is copied out first and released after the
    /// store: a raise inside the value leaves the name holding it, and scope
    /// exit releases it once.
    #[test]
    fn test_displaced_value_is_snapshotted_before_a_computed_store_and_released_after() {
        with_walker(|w| {
            open_scope(w);
            declare(w, TARGET, buffer_plan());
            w.reclaim_flow_sites.insert(HirNodeId::new(STORE));
            // The bare function declares no local, so the minter would hand the
            // snapshot the slot of `TARGET` and the assertion below could not
            // tell the two apart.
            let _ = w.hoist_into_temp(null_value(), Span::new(0, 1));
            let before = run_store(w, null_value());
            let [HirStmt {
                kind: HirStmtKind::VariableDecl(snapshot),
                ..
            }] = &before[..]
            else {
                panic!("only the snapshot precedes the store: {before:?}");
            };
            assert_ne!(snapshot.local, LocalId::new(TARGET));
            let [release] = &w.store_epilogue[..] else {
                panic!("one release follows the store: {:?}", w.store_epilogue);
            };
            let HirStmtKind::DropArray { ptr, .. } = &release.kind else {
                panic!("the buffer plan says `DropArray`: {:?}", release.kind);
            };
            assert!(
                matches!(&ptr.kind, HirExprKind::Local(read) if *read == snapshot.local),
                "the release frees the snapshot, not what the name holds after the store"
            );
        });
    }

    /// A store from a name cannot raise and cannot read what it displaces, so
    /// its release stays ahead of the store and no snapshot is taken.
    #[test]
    fn test_displaced_value_is_released_before_a_store_from_a_name() {
        with_walker(|w| {
            open_scope(w);
            declare(w, TARGET, buffer_plan());
            declare(w, SOURCE, ReleasePlan::ByType);
            w.reclaim_flow_sites.insert(HirNodeId::new(STORE));
            let out = run_store(w, local_operand(SOURCE));
            assert!(matches!(
                out[..],
                [HirStmt {
                    kind: HirStmtKind::DropArray { .. },
                    ..
                }]
            ));
            assert!(w.store_epilogue.is_empty());
        });
    }

    /// A store whose value reads the displaced one releases nothing before it:
    /// the snapshot path owns that case.
    #[test]
    fn test_displaced_value_is_not_released_before_a_store_that_reads_it() {
        with_walker(|w| {
            open_scope(w);
            declare(w, TARGET, buffer_plan());
            w.reclaim_flow_sites.insert(HirNodeId::new(STORE));
            let out = run_store(w, local_operand(TARGET));
            assert!(out.is_empty());
        });
    }

    /// A rebind that moves nothing leaves the release to the store.
    #[test]
    fn test_rebinding_a_name_to_itself_leaves_the_release_to_the_store() {
        with_walker(|w| {
            open_scope(w);
            declare(w, TARGET, buffer_plan());
            let same = AssignedName {
                at: HirNodeId::new(STORE),
                target: LocalId::new(TARGET),
                src: LocalId::new(TARGET),
            };
            assert_eq!(
                w.rebind_stored_name(same, StoreSite::Statement),
                DisplacedBacking::Abandoned
            );
            assert_eq!(pending(w), vec![LocalId::new(TARGET)]);
        });
    }

    /// `let b = a; while (..) { let c = new; a = c; }`. The walk sees the store
    /// once, and a round that never ran leaves `a` holding the value `b` now
    /// releases: passing `c`'s release to `a` would free that value twice.
    /// The source keeps its release and the alias inherits the old one.
    #[test]
    fn test_store_some_path_skips_keeps_the_release_when_an_alias_inherits() {
        with_walker(|w| {
            open_scope(w);
            declare(w, TARGET, buffer_plan());
            declare_alias(w, ALIAS, TARGET);
            open_scope(w);
            declare(w, SOURCE, buffer_plan());
            w.reclaim_flow_sites.insert(HirNodeId::new(STORE));
            let out = run_store(w, local_operand(SOURCE));
            assert!(out.is_empty(), "the alias releases the displaced value");
            assert_eq!(pending(w), vec![LocalId::new(ALIAS), LocalId::new(SOURCE)]);
            let source = Backed::Local(LocalId::new(SOURCE));
            assert_eq!(w.releases.holder(&source), Some(&source));
        });
    }

    /// `let b = a; let c = new; if (..) { a = c; }`: the same refusal when the
    /// source lives beside the target and only the store is conditional.
    #[test]
    fn test_conditional_store_from_an_outer_local_keeps_the_source_release() {
        with_walker(|w| {
            open_scope(w);
            declare(w, TARGET, buffer_plan());
            declare_alias(w, ALIAS, TARGET);
            declare(w, SOURCE, buffer_plan());
            open_scope(w);
            let _ = run_store(w, local_operand(SOURCE));
            let source = Backed::Local(LocalId::new(SOURCE));
            assert_eq!(w.releases.holder(&source), Some(&source));
            assert!(!pending(w).contains(&LocalId::new(TARGET)));
        });
    }

    /// Control: the same aliased target stored into on every path of its own
    /// block takes the release, and the alias keeps the old value's.
    #[test]
    fn test_unconditional_store_passes_the_release_although_an_alias_inherits() {
        with_walker(|w| {
            open_scope(w);
            declare(w, TARGET, buffer_plan());
            declare_alias(w, ALIAS, TARGET);
            declare(w, SOURCE, buffer_plan());
            let _ = run_store(w, local_operand(SOURCE));
            assert_eq!(pending(w), vec![LocalId::new(TARGET), LocalId::new(ALIAS)]);
        });
    }

    /// A store inside a larger expression may sit under one arm of it, so it
    /// passes the release only when the target owned its old value alone: on the
    /// arm that skips the store the target's own exit then releases that value,
    /// which no other name does.
    #[test]
    fn test_nested_store_passes_the_release_when_the_target_owned_its_value_alone() {
        with_walker(|w| {
            open_scope(w);
            declare(w, TARGET, buffer_plan());
            declare(w, SOURCE, buffer_plan());
            let pair = AssignedName {
                at: HirNodeId::new(STORE),
                target: LocalId::new(TARGET),
                src: LocalId::new(SOURCE),
            };
            let _ = w.rebind_stored_name(pair, StoreSite::Nested);
            assert_eq!(pending(w), vec![LocalId::new(TARGET)]);
        });
    }

    /// Control for the pass above: when another name still reaches the displaced
    /// value, the arm that skips the store would release it twice, so the source
    /// keeps its release.
    #[test]
    fn test_nested_store_keeps_the_release_when_an_alias_reaches_the_displaced_value() {
        with_walker(|w| {
            open_scope(w);
            declare(w, TARGET, buffer_plan());
            declare_alias(w, ALIAS, TARGET);
            declare(w, SOURCE, buffer_plan());
            let pair = AssignedName {
                at: HirNodeId::new(STORE),
                target: LocalId::new(TARGET),
                src: LocalId::new(SOURCE),
            };
            let _ = w.rebind_stored_name(pair, StoreSite::Nested);
            let source = Backed::Local(LocalId::new(SOURCE));
            assert_eq!(w.releases.holder(&source), Some(&source));
            assert!(!pending(w).contains(&LocalId::new(TARGET)));
        });
    }

    /// A string accumulator's store is decided where every other local store
    /// is: the value it displaces is copied out, released after the store, and
    /// the store is filed as releasing it. Left to a second decider, the table
    /// recorded the store as handed on while that decider freed the value.
    #[test]
    fn test_accumulator_store_releases_the_displaced_value_and_files_it_released() {
        with_walker(|w| {
            open_scope(w);
            w.local_tys.insert(LocalId::new(TARGET), HirType::String);
            w.register_cleanup(LocalId::new(TARGET));
            w.string_accumulators = StringAccumulators::of_locals([LocalId::new(TARGET)]);
            let concat = HirExpr::new(
                HirNodeId::new(300),
                Span::new(0, 1),
                HirType::String,
                HirExprKind::StringConcat { parts: vec![] },
            );
            let before = run_store(w, concat);
            assert!(
                matches!(
                    before[..],
                    [HirStmt {
                        kind: HirStmtKind::VariableDecl(_),
                        ..
                    }]
                ),
                "only the snapshot precedes the store: {before:?}"
            );
            assert!(
                matches!(
                    w.store_epilogue[..],
                    [HirStmt {
                        kind: HirStmtKind::StringFree(_),
                        ..
                    }]
                ),
                "one string release follows the store: {:?}",
                w.store_epilogue
            );
            let filed = w
                .decisions
                .get(HirNodeId::new(STORE))
                .map(|d| d.normal.clone());
            assert_eq!(filed, Some(ReleaseOwner::StoreReclaims));
        });
    }
}
