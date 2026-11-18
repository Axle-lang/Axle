//! What a store into a field does to the value it displaces.
//!
//! A field is a place that outlives every value it holds: a store ends one
//! generation of the place and begins the next. The generation it begins is
//! released by the next store or, for the last one, by the container's
//! destructor. The generation it ends is decided here, once, in this order:
//!
//! 1. **A local still reads it** (`let old = self.buf` before the store) — the
//!    release is offered to that local, owed at its own block's exit.
//! 2. **Nothing reads it and the field is proven single-owner**
//!    ([`FieldPlan`](super::field_plan::FieldPlan)) — it is snapshotted before
//!    the store and released from the snapshot right after it, with the cleanup
//!    the destructor uses for that field.
//! 3. **Neither** — it is left alone, for the reason [`Decline`] names. Every
//!    such reason leaks rather than frees on a fact nobody proved.
//!
//! The release follows the store, as a `Shared<T>` field's does, so the stored
//! value is computed against a field that still holds a live buffer: a callee
//! reading the field through its receiver reads that buffer, and a value that
//! raises leaves the field holding what it held.
//!
//! Both releases are filed on the function's one registry, against the field's
//! backing before the store rebinds it, so a reader's release and a reclaim of
//! the same generation cannot both be granted.
//!
//! Entry: the walker at an `Assign` whose target is a field. Exit: at most one
//! snapshot pushed ahead of the store, its release handed back for the caller
//! to splice after the store, and the place rebound to what the store places.

use std::collections::HashSet;

use axle_hir::visitor::{self, HirVisit};
use axle_hir::{
    CtorDisposition, HirBlock, HirExpr, HirExprKind, HirFunction, HirFunctionKind, HirLValue,
    HirStmt, HirStmtKind, LocalId, TypeId,
};

use super::decline::Decline;
use super::snapshot::FieldPlace;
use crate::hir_builder::synth_dtor::field_cleanup::OwnedField;
use crate::hir_passes::memory::drop_insertion::decision::facts::{
    displaced_handed_on_site, displaced_leaked_site, displaced_released_site,
};
use crate::hir_passes::memory::drop_insertion::ledger::release::{
    Backed, FieldReader, ReleasePlan, Withheld,
};
use crate::hir_passes::memory::drop_insertion::program::collectors::lvalue_field_key;
use crate::hir_passes::memory::drop_insertion::walk::site_decision::DisplacedStore;
use crate::hir_passes::memory::drop_insertion::walk::walker::Walker;

/// Which rule says whether a field holds a value before a store.
pub(in super::super) enum FieldStoreRule {
    /// Every function but a constructor: a field holds a value before every
    /// store — except the first store into a container `ctor_inline` spliced
    /// into this body, which is that container's initialisation.
    General {
        /// Locals bound to an allocation `ctor_inline` spliced here.
        inlined_containers: HashSet<LocalId>,
        /// `(container, field index)` pairs already initialised, in walk order.
        initialized: HashSet<(LocalId, u32)>,
    },
    /// A constructor: before a field's first store the slot holds whatever
    /// `zero_init` left, and an elided memset leaves garbage. A store displaces
    /// a value only when an earlier store to the same field sits in the body's
    /// own statement list — one that ran unconditionally and placed that value.
    /// That is what releases a field initialiser the constructor assigns over.
    Constructor {
        /// Fields the body's top-level list has already stored.
        stored: HashSet<(TypeId, u32)>,
    },
}

impl FieldStoreRule {
    /// The rule for `f`.
    pub(in super::super) fn for_function(f: &HirFunction) -> Self {
        if matches!(f.kind, HirFunctionKind::Constructor { .. }) {
            return FieldStoreRule::Constructor {
                stored: HashSet::new(),
            };
        }
        FieldStoreRule::General {
            inlined_containers: inlined_container_locals(&f.body),
            initialized: HashSet::new(),
        }
    }

    /// Whether a store into field `index` of `origin` through `receiver`
    /// displaces a value the slot holds, or why not. Asks; records nothing, so
    /// a caller deciding before the store runs sees the slot as it is.
    ///
    /// `straight_line` says the store sits in the body's own statement list.
    pub(in super::super) fn displaced_by(
        &self,
        receiver: &HirExpr,
        origin: TypeId,
        index: u32,
        straight_line: bool,
    ) -> Result<(), Decline> {
        match self {
            FieldStoreRule::General {
                inlined_containers,
                initialized,
            } => match spliced_container(receiver) {
                Some(container)
                    if inlined_containers.contains(&container)
                        && !initialized.contains(&(container, index)) =>
                {
                    Err(Decline::FirstStore)
                }
                Some(_) | None => Ok(()),
            },
            FieldStoreRule::Constructor { stored } => {
                if !straight_line {
                    Err(Decline::NotStraightLine)
                } else if !matches!(receiver.kind, HirExprKind::SelfExpr) {
                    // `stored` tracks this object's `zero_init` fields; another
                    // object's store must not count (see `NotSelfReceiver`).
                    Err(Decline::NotSelfReceiver)
                } else if !stored.contains(&(origin, index)) {
                    Err(Decline::FirstStore)
                } else {
                    Ok(())
                }
            }
        }
    }

    /// Record that the store into field `index` through `receiver` ran: from
    /// here on the slot holds the value it placed.
    pub(in super::super) fn record_store(
        &mut self,
        receiver: &HirExpr,
        origin: TypeId,
        index: u32,
        straight_line: bool,
    ) {
        match self {
            FieldStoreRule::General {
                inlined_containers,
                initialized,
            } => {
                if let Some(container) = spliced_container(receiver) {
                    if inlined_containers.contains(&container) {
                        initialized.insert((container, index));
                    }
                }
            }
            FieldStoreRule::Constructor { stored } => {
                if straight_line && matches!(receiver.kind, HirExprKind::SelfExpr) {
                    stored.insert((origin, index));
                }
            }
        }
    }
}

/// The local a store's receiver names, seen through a `Shared<T>` payload view:
/// the container a spliced constructor may still be filling.
fn spliced_container(receiver: &HirExpr) -> Option<LocalId> {
    match &receiver.kind {
        HirExprKind::Local(container) => Some(*container),
        HirExprKind::Cast(cast) => spliced_container(&cast.expr),
        _ => None,
    }
}

/// What becomes of a displaced value: released by this statement, or left
/// alone for a reason. A named verdict rather than an `Option`, so a clause
/// that reaches no conclusion does not compile.
enum Verdict {
    /// Boxed because the far commoner verdict is the other one.
    Release(Box<OwnedField>),
    Leave(Decline),
}

/// Where the store sits, which decides whether a release can follow it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum StorePlacement {
    /// A statement of its own: the release is spliced right after it.
    Statement,
    /// The value of a block: the store is the last thing the block evaluates.
    BlockValue,
}

impl Walker<'_> {
    /// Decide the fate of the value `store` displaces, when `store` writes a
    /// field — see the module. Returns the release of the snapshot pushed to
    /// `out`, for the caller to splice immediately after the store.
    pub(in super::super) fn handle_field_store(
        &mut self,
        store: &HirExpr,
        out: &mut Vec<HirStmt>,
    ) -> Option<HirStmt> {
        self.settle_field_store(store, out, StorePlacement::Statement)
    }

    /// [`Self::handle_field_store`] for a store parked as the value of a block,
    /// where no release can follow it: the displaced value is left alone.
    pub(in super::super) fn handle_block_value_field_store(
        &mut self,
        store: &HirExpr,
        out: &mut Vec<HirStmt>,
    ) {
        self.settle_field_store(store, out, StorePlacement::BlockValue);
    }

    /// `true` when `expr` is a store whose displaced value this walk would
    /// release from a snapshot. Asks the ledger nothing and records nothing, so
    /// it can be asked before the walk reaches the store.
    pub(in super::super) fn displaces_owned_field_value(&self, expr: &HirExpr) -> bool {
        let HirExprKind::Assign(assign) = &expr.kind else {
            return false;
        };
        let HirLValue::Field {
            receiver,
            index,
            origin,
            ..
        } = &assign.target
        else {
            return false;
        };
        let place = FieldPlace {
            receiver,
            index: *index,
            origin: *origin,
        };
        self.releasable_field(place).is_ok()
    }

    fn settle_field_store(
        &mut self,
        store: &HirExpr,
        out: &mut Vec<HirStmt>,
        placement: StorePlacement,
    ) -> Option<HirStmt> {
        let HirExprKind::Assign(assign) = &store.kind else {
            return None;
        };
        let HirLValue::Field {
            receiver,
            index,
            origin,
            ..
        } = &assign.target
        else {
            return None;
        };
        let place = FieldPlace {
            receiver,
            index: *index,
            origin: *origin,
        };
        let span = store.span;
        let verdict = self.displaced_value_verdict(place, placement);
        let Some(key) = lvalue_field_key(&assign.target) else {
            // A receiver with no shallow root (`a.b.f`) names storage no other
            // spelling resolves to: there is no backing to file against, and
            // nothing a filing could collide with.
            return match verdict {
                Verdict::Release(owned) => {
                    self.file_displaced_store(
                        DisplacedStore::of(store),
                        &displaced_released_site(),
                    );
                    Some(self.snapshot_displaced_field(place, span, &owned, out))
                }
                Verdict::Leave(why) => {
                    self.file_displaced_field_leak(store, why);
                    None
                }
            };
        };
        let field = Backed::Field(key.0, key.1);
        let readers = self.field_aliases.remove(&key).unwrap_or_default();
        self.releases.withdraw(&field);
        let mut release = None;
        if readers.locals.is_empty() {
            match verdict {
                Verdict::Release(owned) => match self.file_displaced_field_value(field) {
                    true => {
                        self.file_displaced_store(
                            DisplacedStore::of(store),
                            &displaced_released_site(),
                        );
                        release = Some(self.snapshot_displaced_field(place, span, &owned, out));
                    }
                    false => self.file_displaced_store(
                        DisplacedStore::of(store),
                        &displaced_handed_on_site(),
                    ),
                },
                Verdict::Leave(why) => {
                    self.file_displaced_field_leak(store, why);
                    let displaced = self
                        .releases
                        .withhold(field, Withheld::DisplacedFieldValue(why));
                    self.honour(displaced);
                }
            }
        } else {
            self.file_displaced_store(DisplacedStore::of(store), &displaced_handed_on_site());
        }
        self.releases.rebind(field);
        self.offer_to_readers(readers.locals);
        release
    }

    /// File the verdict of a store that leaves the value it displaces alone.
    fn file_displaced_field_leak(&mut self, store: &HirExpr, why: Decline) {
        if let Some(reason) = why.leak_reason() {
            self.file_displaced_store(DisplacedStore::of(store), &displaced_leaked_site(reason));
        }
    }

    /// Offer the value a store abandoned to the locals that still read it.
    ///
    /// Offered, not given: only the first reader's claim is granted. Two locals
    /// reading the same field before the store (`let a = self.f; let b =
    /// self.f;`) reach one buffer, and a per-reader release would free it
    /// twice.
    fn offer_to_readers(&mut self, readers: Vec<FieldReader>) {
        for reader in readers {
            // The release belongs to the reader's **own** block, not to the one
            // the store sits in. Offering it to a reader whose block has already
            // closed would emit the free for a binding the source no longer
            // names, on a path where that block may never have run.
            if !self.scope_is_open(reader.scope) {
                continue;
            }
            // A reader that escapes (moved into a callee, returned) is
            // withheld, and its claim comes back refused — its new owner frees
            // the buffer.
            if self
                .releases
                .claim(Backed::Local(reader.local), ReleasePlan::ByType)
                .is_granted()
            {
                self.register_cleanup_in(reader.local, reader.scope);
            }
        }
    }

    /// The fate of the value a store into `place` displaces, under this
    /// function's [`FieldStoreRule`].
    fn displaced_value_verdict(
        &mut self,
        place: FieldPlace<'_>,
        placement: StorePlacement,
    ) -> Verdict {
        let straight_line = self.is_straight_line();
        let releasable = self.releasable_field(place);
        self.field_stores
            .record_store(place.receiver, place.origin, place.index, straight_line);
        match (releasable, placement) {
            (Ok(_), StorePlacement::BlockValue) => Verdict::Leave(Decline::BlockValue),
            (Ok(field), StorePlacement::Statement) => Verdict::Release(Box::new(field)),
            (Err(why), _) => Verdict::Leave(why),
        }
    }

    /// What releasing the value a store into `place` displaces would free, or
    /// the reason it is left alone. Asks; records nothing.
    fn releasable_field(&self, place: FieldPlace<'_>) -> Result<OwnedField, Decline> {
        if !is_pure_place(place.receiver) {
            return Err(Decline::ImpureReceiver);
        }
        self.field_stores.displaced_by(
            place.receiver,
            place.origin,
            place.index,
            self.is_straight_line(),
        )?;
        let plan = self
            .field_plan
            .lookup(place.origin, place.index)
            .ok_or(Decline::NotEligible)?;
        Ok(OwnedField {
            index: place.index,
            ty: plan.ty.clone(),
            cleanup: plan.cleanup.clone(),
        })
    }

    /// `true` when the walk is in the body's own statement list.
    pub(in super::super) fn is_straight_line(&self) -> bool {
        self.exits.depth() == 1
    }
}

/// `true` when re-reading `expr` has no observable effect — a bare receiver
/// (`self`, a parameter, a local), a field projection chain of one, or one of
/// its slots at a position that is arithmetic over names. A call or a deref is
/// excluded, so the release never evaluates a receiver a second time.
fn is_pure_place(expr: &HirExpr) -> bool {
    if let HirExprKind::Field(fe) | HirExprKind::SafeField(fe) = &expr.kind {
        return is_pure_place(&fe.receiver);
    }
    if let HirExprKind::Cast(c) = &expr.kind {
        return is_pure_place(&c.expr);
    }
    // One slot of a pure place, at a position that reads the same twice: the
    // element of an array whose field a store writes through.
    if let HirExprKind::Index(slot) = &expr.kind {
        return is_pure_place(&slot.receiver) && slot.idx.is_pure_arith_leaf();
    }
    matches!(
        expr.kind,
        HirExprKind::SelfExpr | HirExprKind::Param(_) | HirExprKind::Local(_)
    )
}

/// Locals bound by a `let` whose initialiser is an allocation `ctor_inline`
/// spliced — the inlined containers whose first store per field is their
/// initialisation.
fn inlined_container_locals(block: &HirBlock) -> HashSet<LocalId> {
    struct Collect {
        out: HashSet<LocalId>,
    }
    impl HirVisit for Collect {
        fn visit_stmt(&mut self, s: &HirStmt) {
            if let HirStmtKind::VariableDecl(d) = &s.kind {
                // A spliced container is one on whichever tier it landed: the
                // promotion to the arena keeps the disposition, and the first
                // store per field is still its initialisation.
                if d.init.as_ref().is_some_and(|init| {
                    init.alloc_ctor_disposition() == Some(CtorDisposition::InlinedAtSite)
                }) {
                    self.out.insert(d.local);
                }
            }
            visitor::walk_hir_stmt(self, s);
        }
    }
    let mut collect = Collect {
        out: HashSet::new(),
    };
    collect.visit_block(block);
    collect.out
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir::{
        AccessBytes, FunctionId, HirAssignExpr, HirCallExpr, HirCallTarget, HirFieldExpr,
        HirNodeId, HirType, ParamId,
    };
    use axle_sema_kernel::ownership::decide::{LeakReason, ReleaseOwner};
    use axle_sema_kernel::ownership::Origin;

    use super::*;
    use crate::hir_builder::synth_dtor::field_cleanup::FieldCleanup;
    use crate::hir_passes::memory::drop_insertion::fields::field_plan::{FieldPlan, FieldRelease};
    use crate::hir_passes::memory::drop_insertion::ledger::release::FieldReaders;
    use crate::hir_passes::memory::drop_insertion::ledger::scope::{CleanupEntry, ScopeSerial};
    use crate::hir_passes::memory::drop_insertion::program::collectors::PlaceRoot;
    use crate::hir_passes::memory::drop_insertion::test_support::with_field_plan;

    fn holder() -> TypeId {
        TypeId::new(1)
    }

    fn expr(ty: HirType, kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::new(0, 1), ty, kind)
    }

    fn self_recv() -> HirExpr {
        expr(HirType::heap_owned_class(holder()), HirExprKind::SelfExpr)
    }

    fn local_recv(slot: u32) -> HirExpr {
        expr(
            HirType::heap_owned_class(holder()),
            HirExprKind::Local(LocalId::new(slot)),
        )
    }

    /// A value that does not read the field it is stored into.
    fn other_value() -> HirExpr {
        expr(HirType::String, HirExprKind::Local(LocalId::new(9)))
    }

    /// `receiver.field#0 = value`
    fn store(receiver: HirExpr, value: HirExpr) -> HirExpr {
        expr(
            HirType::Unit,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Field {
                    receiver: Box::new(receiver),
                    index: 0,
                    origin: holder(),
                    bytes: AccessBytes::default(),
                },
                value: Box::new(value),
            }),
        )
    }

    /// A plan that proves `holder.field#0` single-owner.
    fn eligible() -> FieldPlan {
        FieldPlan::admitting(
            holder(),
            0,
            FieldRelease {
                ty: HirType::String,
                cleanup: FieldCleanup::FreeString,
            },
        )
    }

    fn open_scope(w: &mut Walker<'_>) -> ScopeSerial {
        w.exits.open().expect("a serial is available")
    }

    /// The release the store hands back for after itself. A snapshot sits
    /// ahead of the store exactly when a release follows it.
    fn release_after(w: &mut Walker<'_>, store: &HirExpr) -> Option<HirStmt> {
        let mut out = Vec::new();
        let release = w.handle_field_store(store, &mut out);
        assert_eq!(
            out.len(),
            usize::from(release.is_some()),
            "a snapshot is spliced ahead of the store when, and only when, a release follows it"
        );
        release
    }

    /// How many releases the store schedules after itself.
    fn released_after(w: &mut Walker<'_>, store: &HirExpr) -> usize {
        usize::from(release_after(w, store).is_some())
    }

    #[test]
    fn test_field_store_each_store_through_one_place_releases_what_it_displaces() {
        with_field_plan(eligible(), |w| {
            open_scope(w);
            assert_eq!(released_after(w, &store(self_recv(), other_value())), 1);
            assert_eq!(
                released_after(w, &store(self_recv(), other_value())),
                1,
                "a second store ends another generation of the place, so its \
                 release is not a repeat of the first"
            );
        });
    }

    #[test]
    fn test_field_store_ineligible_field_releases_nothing() {
        with_field_plan(FieldPlan::default(), |w| {
            open_scope(w);
            assert_eq!(released_after(w, &store(self_recv(), other_value())), 0);
        });
    }

    /// The verdict of the store, filed under the store's own node.
    fn verdict_of(w: &Walker<'_>, store: &HirExpr) -> Option<ReleaseOwner<LocalId, HirNodeId>> {
        w.decisions
            .get(store.id)
            .map(|decision| decision.normal.clone())
    }

    /// A store whose displaced value is released files that the store reclaims
    /// it, so the verifier sees a reclaim as it sees an allocation.
    #[test]
    fn test_field_store_files_a_released_value_as_reclaimed_by_the_store() {
        with_field_plan(eligible(), |w| {
            open_scope(w);
            let store = store(self_recv(), other_value());
            assert_eq!(released_after(w, &store), 1);
            assert_eq!(verdict_of(w, &store), Some(ReleaseOwner::StoreReclaims));
        });
    }

    /// A store whose displaced value is left alone files why, never silence.
    #[test]
    fn test_field_store_files_an_ineligible_field_as_a_declared_leak() {
        with_field_plan(FieldPlan::default(), |w| {
            open_scope(w);
            let store = store(self_recv(), other_value());
            assert_eq!(released_after(w, &store), 0);
            assert_eq!(
                verdict_of(w, &store),
                Some(ReleaseOwner::Leaked {
                    reason: LeakReason::DisplacedValueShared
                })
            );
        });
    }

    /// A callee that reads the field through its receiver reads the old buffer,
    /// which is still live while the value is computed: the release follows the
    /// store.
    #[test]
    fn test_field_store_value_reading_the_field_still_releases_after_the_store() {
        with_field_plan(eligible(), |w| {
            open_scope(w);
            let reads_old = expr(
                HirType::String,
                HirExprKind::Field(HirFieldExpr::new(Box::new(self_recv()), 0, holder())),
            );
            assert_eq!(released_after(w, &store(self_recv(), reads_old)), 1);
        });
    }

    /// The snapshot is a read of the field and the release frees that snapshot,
    /// not the field: by then the field names the stored value.
    #[test]
    fn test_field_store_releases_the_snapshot_not_the_field() {
        with_field_plan(eligible(), |w| {
            open_scope(w);
            let mut out = Vec::new();
            let release = w
                .handle_field_store(&store(self_recv(), other_value()), &mut out)
                .expect("an eligible displaced value is released");
            let HirStmtKind::VariableDecl(snapshot) = &out[0].kind else {
                panic!("the snapshot is the declaration pushed ahead of the store");
            };
            assert!(
                matches!(
                    snapshot.init.as_ref().map(|init| &init.kind),
                    Some(HirExprKind::Field(_))
                ),
                "the snapshot reads the field before the store runs"
            );
            let HirStmtKind::StringFree(freed) = &release.kind else {
                panic!("a string field is released with its string free");
            };
            assert!(
                matches!(&freed.kind, HirExprKind::Local(local) if *local == snapshot.local),
                "the release frees the snapshot, so it cannot free the stored value"
            );
        });
    }

    /// A store that is the value of a block has nothing after it to run the
    /// release at: it is left alone and the ledger says so.
    #[test]
    fn test_field_store_as_a_block_value_snapshots_and_releases_nothing() {
        with_field_plan(eligible(), |w| {
            open_scope(w);
            let mut out = Vec::new();
            w.handle_block_value_field_store(&store(self_recv(), other_value()), &mut out);
            assert!(out.is_empty(), "no snapshot without a release to follow it");
        });
    }

    #[test]
    fn test_field_store_displaces_owned_value_is_asked_without_filing() {
        with_field_plan(eligible(), |w| {
            open_scope(w);
            let assignment = store(self_recv(), other_value());
            assert!(w.displaces_owned_field_value(&assignment));
            assert!(
                w.displaces_owned_field_value(&assignment),
                "asking records nothing, so a second ask answers the same"
            );
            assert_eq!(released_after(w, &assignment), 1);
        });
    }

    #[test]
    fn test_field_store_displaces_owned_value_refuses_what_the_walk_would_leave() {
        with_field_plan(FieldPlan::default(), |w| {
            open_scope(w);
            assert!(!w.displaces_owned_field_value(&store(self_recv(), other_value())));
        });
        with_field_plan(eligible(), |w| {
            open_scope(w);
            w.field_stores = FieldStoreRule::Constructor {
                stored: HashSet::new(),
            };
            assert!(
                !w.displaces_owned_field_value(&store(self_recv(), other_value())),
                "a constructor's first store fills the slot, there is nothing to snapshot"
            );
            assert!(!w.displaces_owned_field_value(&other_value()));
        });
    }

    #[test]
    fn test_field_store_value_a_local_still_reads_is_left_to_that_local() {
        with_field_plan(eligible(), |w| {
            let serial = open_scope(w);
            let mut readers = FieldReaders::default();
            readers.locals.push(FieldReader {
                local: LocalId::new(3),
                scope: serial,
            });
            w.field_aliases.insert((PlaceRoot::SelfRecv, 0), readers);
            assert_eq!(
                released_after(w, &store(self_recv(), other_value())),
                0,
                "the old value still has a name: releasing it at the store frees it under that name"
            );
            assert!(w.field_aliases.is_empty());
        });
    }

    #[test]
    fn test_field_store_first_store_into_an_inlined_container_releases_nothing() {
        with_field_plan(eligible(), |w| {
            open_scope(w);
            w.field_stores = FieldStoreRule::General {
                inlined_containers: HashSet::from([LocalId::new(2)]),
                initialized: HashSet::new(),
            };
            assert_eq!(released_after(w, &store(local_recv(2), other_value())), 0);
            assert_eq!(released_after(w, &store(local_recv(2), other_value())), 1);
        });
    }

    #[test]
    fn test_field_store_constructor_releases_only_after_an_earlier_store() {
        with_field_plan(eligible(), |w| {
            open_scope(w);
            w.field_stores = FieldStoreRule::Constructor {
                stored: HashSet::new(),
            };
            assert_eq!(
                released_after(w, &store(self_recv(), other_value())),
                0,
                "a constructor's first store displaces whatever zero_init left"
            );
            assert_eq!(
                released_after(w, &store(self_recv(), other_value())),
                1,
                "the decline closed the generation the first store ended, not the \
                 one it began — without the rebind the second store's release is refused"
            );
        });
    }

    #[test]
    fn test_field_store_constructor_store_in_a_nested_block_releases_nothing() {
        with_field_plan(eligible(), |w| {
            open_scope(w);
            w.field_stores = FieldStoreRule::Constructor {
                stored: HashSet::new(),
            };
            released_after(w, &store(self_recv(), other_value()));
            open_scope(w);
            assert_eq!(
                released_after(w, &store(self_recv(), other_value())),
                0,
                "whether the earlier store ran is not known inside a branch"
            );
        });
    }

    /// A constructor's first store through another object's receiver says
    /// nothing about this object's fields: it neither releases anything nor
    /// marks the pair as stored, so the first store to `self` is still the one
    /// that displaces what `zero_init` left.
    #[test]
    fn test_field_store_constructor_store_through_another_receiver_does_not_mark_the_field() {
        with_field_plan(eligible(), |w| {
            open_scope(w);
            w.field_stores = FieldStoreRule::Constructor {
                stored: HashSet::new(),
            };
            let parent = expr(
                HirType::heap_owned_class(holder()),
                HirExprKind::Param(ParamId::new(1)),
            );
            assert_eq!(
                released_after(w, &store(parent, other_value())),
                0,
                "another object's old field value is not this constructor's to release"
            );
            assert_eq!(
                released_after(w, &store(self_recv(), other_value())),
                0,
                "the self store is the field's first initialisation, not a move"
            );
            assert_eq!(
                released_after(w, &store(self_recv(), other_value())),
                1,
                "only the second self store ends a generation the constructor placed"
            );
        });
    }

    /// A store whose value reads a *sibling* field of the same object releases
    /// the displaced value as usual.
    #[test]
    fn test_field_store_value_reading_a_sibling_field_still_releases_the_displaced_value() {
        with_field_plan(eligible(), |w| {
            open_scope(w);
            let reads_sibling = expr(
                HirType::String,
                HirExprKind::Field(HirFieldExpr::new(Box::new(self_recv()), 1, holder())),
            );
            assert_eq!(
                released_after(w, &store(self_recv(), reads_sibling)),
                1,
                "the value reads field 1 and the store overwrites field 0"
            );
        });
    }

    fn call_value() -> HirExpr {
        expr(
            HirType::String,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Function(FunctionId::new(0)),
                args: vec![],
                callee_span: Span::new(0, 1),
                effect: Default::default(),
            }),
        )
    }

    /// A call in the stored value reads the field through an accessor while the
    /// old buffer is still live, so a viewed field releases like any other.
    #[test]
    fn test_field_store_call_value_over_a_viewed_field_releases_after_the_store() {
        with_field_plan(eligible().with_accessor_of(holder(), 0), |w| {
            open_scope(w);
            assert_eq!(released_after(w, &store(self_recv(), call_value())), 1);
        });
    }

    #[test]
    fn test_field_store_call_value_over_an_unviewed_field_still_releases() {
        with_field_plan(eligible(), |w| {
            open_scope(w);
            assert_eq!(released_after(w, &store(self_recv(), call_value())), 1);
        });
    }

    #[test]
    fn test_field_store_plain_value_over_a_viewed_field_still_releases() {
        with_field_plan(eligible().with_accessor_of(holder(), 0), |w| {
            open_scope(w);
            assert_eq!(released_after(w, &store(self_recv(), other_value())), 1);
        });
    }

    /// A receiver that is a call is evaluated once by the store and would be
    /// evaluated again by the release, so the displaced value is left alone.
    #[test]
    fn test_field_store_through_a_call_receiver_releases_nothing() {
        with_field_plan(eligible(), |w| {
            open_scope(w);
            let call_receiver = expr(
                HirType::heap_owned_class(holder()),
                HirExprKind::Call(HirCallExpr {
                    target: HirCallTarget::Function(FunctionId::new(0)),
                    args: vec![],
                    callee_span: Span::new(0, 1),
                    effect: Default::default(),
                }),
            );
            assert_eq!(
                released_after(w, &store(call_receiver, other_value())),
                0,
                "re-reading a call-produced receiver would call it a second time"
            );
        });
    }

    /// A live reader of the displaced value is offered its release, and the
    /// store itself releases nothing: the one name that still reads the old
    /// buffer owns its free, exactly once.
    #[test]
    fn test_field_store_hands_the_displaced_value_to_a_live_reader_exactly_once() {
        with_field_plan(eligible(), |w| {
            let serial = open_scope(w);
            w.releases
                .originate(Backed::Local(LocalId::new(3)), Origin::Held);
            let mut readers = FieldReaders::default();
            readers.locals.push(FieldReader {
                local: LocalId::new(3),
                scope: serial,
            });
            w.field_aliases.insert((PlaceRoot::SelfRecv, 0), readers);
            assert_eq!(
                released_after(w, &store(self_recv(), other_value())),
                0,
                "the store leaves the displaced value to the reader that still names it"
            );
            let released: Vec<LocalId> = w
                .exits
                .entries()
                .filter_map(CleanupEntry::released_local)
                .collect();
            assert_eq!(
                released,
                vec![LocalId::new(3)],
                "the reader's block owes the one release, and nothing else is filed"
            );
        });
    }

    /// The first-store exemption belongs to the container `ctor_inline` spliced
    /// into this body. Another object's first store into the same field holds a
    /// value this body placed, and releases what it displaces.
    #[test]
    fn test_field_store_into_a_container_not_spliced_here_releases_on_its_first_store() {
        with_field_plan(eligible(), |w| {
            open_scope(w);
            w.field_stores = FieldStoreRule::General {
                inlined_containers: HashSet::from([LocalId::new(2)]),
                initialized: HashSet::new(),
            };
            assert_eq!(
                released_after(w, &store(local_recv(3), other_value())),
                1,
                "local 3 is not an inlined container, so its first store is not an initialisation"
            );
        });
    }
}
