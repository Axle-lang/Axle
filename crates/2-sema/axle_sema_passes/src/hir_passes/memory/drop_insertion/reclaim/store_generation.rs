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
//!    (`x = c`) puts both names on `c`'s backing, and the release moves with
//!    the name only when that is safe on every path: [`super::store_rebind`].
//! 3. **What nobody can prove.** Any other shape keeps leaking the old value
//!    and never releases a value twice.
//!
//! ```text
//!   x = v
//!     │
//!     ├─ settled elsewhere ──► nothing here
//!     │      a flag, a planned join, an earlier handover
//!     │
//!     ├─ string accumulator ──► snapshot, store, release the snapshot
//!     │
//!     ├─ x owns the old value alone ──► release_displaced_here
//!     │      build the release, then move the name; a name that
//!     │      inherits the old value takes its release instead
//!     │
//!     └─ otherwise ──► leave_displaced
//!            a joined task, then a second name, then the refusal
//! ```
//!
//! Entry: the store as sema left it, with the ledger and scope stack at the
//! walk position of the store. Exit: the ledger and the scope stack agree about
//! the new generation, the store's verdict is filed, and the release of the old
//! value is in the statement list (before the store when the new value is a
//! name, after it from a snapshot otherwise).

use axle_diagnostics::Span;
use axle_hir_core::ids::{HirNodeId, LocalId};
use axle_hir_core::verdict::LeakReason;

use axle_hir::build::NodeBuilder;
use axle_hir::expr::{HirAssignExpr, HirExpr, HirExprKind, HirLValue};
use axle_hir::stmt::HirStmt;

use axle_sema_facts::ownership::reclaim::is_fresh_owned_alloc;

use super::alias_handoff::AliasHandoff;
use super::joined_displaced::AfterTasks;
use super::store_rebind::{DisplacedBacking, StoreSite};
use super::value_reads::value_reads_local;
use crate::hir_passes::memory::drop_insertion::decision::facts::{
    displaced_handed_on_site, displaced_leaked_site, displaced_released_site, DisplacedLeft,
    DisplacedLocal,
};
use crate::hir_passes::memory::drop_insertion::decision::SiteFacts;
use crate::hir_passes::memory::drop_insertion::ledger::release::{Backed, Withheld};
use crate::hir_passes::memory::drop_insertion::program::collectors::AssignedName;
use crate::hir_passes::memory::drop_insertion::walk::site_decision::DisplacedStore;
use crate::hir_passes::memory::drop_insertion::walk::walker::Walker;

impl Walker<'_> {
    /// Settle the value a store into an owned local displaces, and file the
    /// store's verdict.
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
            HirLValue::Local(local) => *local,
            // A parameter left on the caller's name, or a place behind a
            // pointer: no name here is proven to own what the store displaces.
            HirLValue::Param(_) | HirLValue::Deref(_) => {
                let facts = displaced_leaked_site(LeakReason::DisplacedOwnerUnproven);
                self.file_displaced_store(DisplacedStore::of(e), &facts);
                return;
            }
            HirLValue::Field { .. } | HirLValue::Index { .. } | HirLValue::Error => return,
        };
        if self.store_is_settled_elsewhere(local, e.id) {
            return;
        }
        if self.string_accumulators.contains(local) {
            self.release_accumulator_displaced(e, local, span, out);
            return;
        }
        let displaced = DisplacedLocal {
            alone: self.holds_its_value_alone(local),
            distinct_from_displaced: self.new_value_is_distinct_from(&assign.value, local),
        };
        let owned_here = self.displaced_value_is_released_here(local, e.id);
        let facts = match owned_here && displaced.distinct_from_displaced {
            true => self.release_displaced_here(e.id, local, &assign.value, span, out),
            false => self.leave_displaced(e.id, local, assign, displaced, span, out),
        };
        self.file_displaced_store(DisplacedStore::of(e), &facts);
    }

    /// `true` when another door settles the store into `local`: a flagged name's
    /// `flagged_store` (the displaced value may have left on some paths, which
    /// only the flag tells), a planned join, or a store an earlier rebind
    /// already handed on.
    fn store_is_settled_elsewhere(&self, local: LocalId, store: HirNodeId) -> bool {
        self.flag_of(local).is_some()
            || self.handed_on.contains(&store)
            || self.drop_flags.join_source(local).is_some()
    }

    /// Release the old value of `local` here, then move the name.
    ///
    /// The release is built before the move: its shape is read from the plan
    /// the ledger holds for `local`, which after the move is the plan of the
    /// storage `local` joined. Where it runs depends on the new value. A read of
    /// a name cannot raise and cannot read what it displaces, so the release
    /// goes ahead of the store. Any other value can do both, so the old value is
    /// copied into a temp first and released after the store
    /// (`let old = x; x = v; release(old)`): `v` sees a live buffer, and a `v`
    /// that raises leaves `x` holding what it held for scope exit to release
    /// once.
    fn release_displaced_here(
        &mut self,
        store: HirNodeId,
        local: LocalId,
        value: &HirExpr,
        span: Span,
        out: &mut Vec<HirStmt>,
    ) -> SiteFacts {
        let Some(src) = value.peel_to_local() else {
            let release = self.release_over_snapshot(local, span, out);
            self.store_epilogue.push(release);
            return displaced_released_site();
        };
        let release = self.mk_dec_stmt(local, span);
        let pair = AssignedName {
            at: store,
            target: local,
            src,
        };
        match self.rebind_stored_name(pair, StoreSite::Statement) {
            DisplacedBacking::HandedOn => displaced_handed_on_site(),
            DisplacedBacking::StillNamed => displaced_leaked_site(LeakReason::DisplacedValueShared),
            DisplacedBacking::Abandoned => {
                out.push(release);
                displaced_released_site()
            }
        }
    }

    /// Leave the old value of `local` to whoever can be proven to release it: a
    /// release held until the joined tasks end, a second name on the old value,
    /// or nobody, which is the store's own refusal.
    fn leave_displaced(
        &mut self,
        store: HirNodeId,
        local: LocalId,
        assign: &HirAssignExpr,
        displaced: DisplacedLocal,
        span: Span,
        out: &mut Vec<HirStmt>,
    ) -> SiteFacts {
        let after_tasks = self.release_displaced_after_tasks(local, &assign.value, span, out);
        if after_tasks == AfterTasks::Filed {
            return displaced_handed_on_site();
        }
        let refused = DisplacedLeft::of_local(displaced).facts();
        let Some(src) = assign.value.peel_to_local() else {
            return match self.hand_displaced_to_alias(local, &assign.value) {
                AliasHandoff::HandedOn => displaced_handed_on_site(),
                AliasHandoff::Refused => refused,
            };
        };
        let pair = AssignedName {
            at: store,
            target: local,
            src,
        };
        match self.rebind_stored_name(pair, StoreSite::Statement) {
            DisplacedBacking::HandedOn => displaced_handed_on_site(),
            DisplacedBacking::StillNamed => displaced_leaked_site(LeakReason::DisplacedValueShared),
            DisplacedBacking::Abandoned => refused,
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
        let held_alone =
            self.holds_its_value_alone(local) || self.withheld_only_for_its_departure(local);
        self.reclaim_flow_sites.contains(&store) && held_alone
    }

    /// `true` when the one reason no release is filed for `local` is that its
    /// value moves out later, and no other name holds that value.
    fn withheld_only_for_its_departure(&self, local: LocalId) -> bool {
        let moves_out = matches!(
            self.releases.withheld_reason(&Backed::Local(local)),
            Some(Withheld::MovedOut)
        );
        let accumulates = self.string_accumulators.contains(local);
        moves_out && self.no_other_name_holds(local) && !accumulates
    }

    /// `true` when no other release reaches the value `local` holds: it is not
    /// a string accumulator, nothing frees it by hand, and the ledger files it
    /// under `local` or under no name yet.
    pub(super) fn holds_its_value_alone(&self, local: LocalId) -> bool {
        !self.string_accumulators.contains(local)
            && !self.released_elsewhere(local)
            && self.no_other_name_holds(local)
    }

    /// `true` when the ledger files the release of `local`'s value under
    /// `local` itself, or under no name yet.
    fn no_other_name_holds(&self, local: LocalId) -> bool {
        let name = Backed::Local(local);
        self.releases
            .holder(&name)
            .is_none_or(|holder| *holder == name)
    }

    /// `true` when the new `value` cannot be the value `local` holds now, so a
    /// release of the old one after the store leaves the new one alone.
    ///
    /// A value that does not read `local` qualifies; one that does (`x = f(x)`)
    /// only as an allocation or a call handing its result over, since a call
    /// that may return its argument would be released as the value it just
    /// produced.
    pub(in super::super) fn new_value_is_distinct_from(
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
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, LocalId};
    use axle_hir_core::ty::HirType;

    use axle_hir::expr::{HirExpr, HirExprKind, HirLValue};
    use axle_hir::stmt::{HirStmt, HirStmtKind};

    use axle_sema_ownership::decide::ReleaseOwner;
    use axle_sema_ownership::ledger::Origin;

    use super::super::store_rebind::{DisplacedBacking, StoreSite};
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
            axle_hir_core::ty::HirType::Unit,
            HirExprKind::Assign(axle_hir::expr::HirAssignExpr {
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

    /// Plans that differ do not pass the release on: the target's own exit would
    /// free the joined storage in the wrong shape. The source cannot run it either,
    /// its block ending while the target still reads that storage.
    #[test]
    fn test_store_between_differently_filed_locals_releases_through_neither() {
        with_walker(|w| {
            open_scope(w);
            declare(w, TARGET, buffer_plan());
            open_scope(w);
            declare(w, SOURCE, ReleasePlan::ByType);
            let _ = run_store(w, local_operand(SOURCE));
            let source = Backed::Local(LocalId::new(SOURCE));
            assert_eq!(w.releases.holder(&source), None);
            assert!(pending(w).is_empty());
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
    /// The alias inherits the old one, and `c` keeps none: its block ends on each
    /// round, and `a` reads the value past it.
    #[test]
    fn test_store_some_path_skips_releases_only_the_old_value_when_an_alias_inherits() {
        with_walker(|w| {
            open_scope(w);
            declare(w, TARGET, buffer_plan());
            declare_alias(w, ALIAS, TARGET);
            open_scope(w);
            declare(w, SOURCE, buffer_plan());
            w.reclaim_flow_sites.insert(HirNodeId::new(STORE));
            let out = run_store(w, local_operand(SOURCE));
            assert!(out.is_empty(), "the alias releases the displaced value");
            assert_eq!(pending(w), vec![LocalId::new(ALIAS)]);
            let source = Backed::Local(LocalId::new(SOURCE));
            assert_eq!(w.releases.holder(&source), None);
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
