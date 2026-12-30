//! What a store into a field does to the value it displaces.
//!
//! A field is a place that outlives every value it holds: a store ends one
//! generation of the place and begins the next. The generation it begins is
//! released by the next store or, for the last one, by the container's
//! destructor. The generation it ends is decided here, once, in this order:
//!
//! 1. **A local still reads it** (`let old = self.buf` before the store) — the
//!    release is offered to that local, owed at its own block's exit. The value is
//!    left alone instead when a literal carries another name's value in the field, which
//!    that name may release under the local, and when a part of the old object was given
//!    to an owner (`self.head = first.next;`), which would release it twice.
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

use axle_hir_core::ids::{HirNodeId, LocalId};
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::LeakReason;

use axle_hir::expr::{HirExpr, HirExprKind, HirLValue};
use axle_hir::stmt::HirStmt;

use axle_sema_decisions::{Blocker, Outcome};
use axle_sema_ownership::ledger::Claim;

use super::decline::Decline;
use super::field_release::FieldRelease;
use super::snapshot::FieldPlace;
use crate::hir_passes::memory::drop_insertion::decision::facts::{
    displaced_handed_on_site, displaced_leaked_site, displaced_released_site, DisplacedLeft,
};
use crate::hir_passes::memory::drop_insertion::decision::journal::{
    note_name_release, ReleaseSite,
};
use crate::hir_passes::memory::drop_insertion::ledger::release::{
    Backed, FieldReader, ReleasePlan, Withheld,
};
use crate::hir_passes::memory::drop_insertion::program::collectors::RootedField;
use crate::hir_passes::memory::drop_insertion::walk::site_decision::DisplacedStore;
use crate::hir_passes::memory::drop_insertion::walk::walker::Walker;
use crate::hir_passes::synth_destructors::field_cleanup::OwnedField;

/// What becomes of a displaced value: released by this statement, or left
/// alone for a reason. A named verdict rather than an `Option`, so a clause
/// that reaches no conclusion does not compile.
enum Verdict {
    /// Boxed because the far commoner verdict is the other one.
    Release(Box<OwnedField>),
    Leave(Decline),
}

impl Verdict {
    /// The settlement of a store whose receiver has no shallow root (`a.b.f`): no other
    /// spelling resolves to that storage, so nothing could claim it too.
    fn into_settlement(self) -> Settlement {
        match self {
            Verdict::Release(owned) => Settlement::Released(owned),
            Verdict::Leave(why) => Settlement::Left(why),
        }
    }
}

/// Who answers for a displaced value, once the registry was asked.
#[must_use]
enum Settlement {
    /// This store: the release of the snapshot follows it.
    Released(Box<OwnedField>),
    /// A name: one that reads the value, or one that already held its release.
    HandedOn,
    /// Nobody, for the reason the clause names.
    Left(Decline),
    /// Nobody: who owns the value was never proven.
    Unproven,
}

/// What became of the value offered to the locals that still read it.
#[must_use]
#[derive(Clone, Copy, PartialEq, Eq)]
enum ReaderOffer {
    /// No local read it.
    NoReader,
    /// One reader releases it.
    Taken,
    /// A reader's storage already has a releaser elsewhere.
    SpokenFor,
    /// No reader could be given it.
    NobodyTook,
}

impl ReaderOffer {
    /// The offer after a reader turned out to be released elsewhere.
    fn spoken_for(self) -> Self {
        match self {
            ReaderOffer::Taken => ReaderOffer::Taken,
            ReaderOffer::NoReader | ReaderOffer::SpokenFor | ReaderOffer::NobodyTook => {
                ReaderOffer::SpokenFor
            }
        }
    }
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
        let release = self.settle_field_store(store, out, StorePlacement::Statement)?;
        Some(self.once_the_field_is_taken_over(store, release))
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

        let verdict = self.displaced_value_verdict(place, placement);
        let settlement = match RootedField::stored_by(&assign.target) {
            Some(stored) => self.settle_on_the_registry(stored, place, verdict, store.id),
            None => verdict.into_settlement(),
        };
        self.file_settlement(store, &settlement);
        match settlement {
            Settlement::Released(owned) => {
                Some(self.snapshot_displaced_field(place, store.span, &owned, out))
            }
            Settlement::HandedOn | Settlement::Left(_) | Settlement::Unproven => None,
        }
    }

    /// Close the generation `stored` held and open the one the store begins. The locals
    /// that read the old value come first: they still name it below the store.
    fn settle_on_the_registry(
        &mut self,
        stored: RootedField,
        place: FieldPlace<'_>,
        verdict: Verdict,
        store: HirNodeId,
    ) -> Settlement {
        let field = Backed::Field(stored);
        let readers = self
            .field_aliases
            .remove(&stored)
            .unwrap_or_default()
            .locals;
        let no_reader_may_release = self.why_readers_may_not_release(&readers, place);

        self.releases.withdraw(&field);
        let settlement = match (readers.is_empty(), no_reader_may_release) {
            (true, _) => self.settle_unread_value(field, verdict),
            (false, Some(why)) => self.settle_unread_value(field, Verdict::Leave(why)),
            (false, None) => Settlement::HandedOn,
        };
        self.releases.rebind(field);

        if matches!(settlement, Settlement::HandedOn) {
            match self.offer_to_readers(readers) {
                ReaderOffer::NobodyTook => self.note_value_no_reader_took(store),
                ReaderOffer::NoReader | ReaderOffer::Taken | ReaderOffer::SpokenFor => {}
            }
        }
        settlement
    }

    /// Why the locals that read the value of `place` may not release it, if they may not.
    fn why_readers_may_not_release(
        &self,
        readers: &[FieldReader],
        place: FieldPlace<'_>,
    ) -> Option<Decline> {
        let is_carried = self.tables.field_plan.is_carried(place.origin, place.index);
        if is_carried {
            return Some(Decline::Carried);
        }
        let gave_a_part = readers.iter().any(|reader| self.gave_a_part(reader.local));
        gave_a_part.then_some(Decline::PartGivenAway)
    }

    /// `true` when something inside the object `reader` names was given to an owner. The
    /// slots of an array are left out: the element proofs follow who takes their objects.
    fn gave_a_part(&self, reader: LocalId) -> bool {
        let is_array = self.local_tys.get(&reader).is_some_and(HirType::is_array);
        !is_array && self.given_out_of.contains(&reader)
    }

    /// Ask the registry for the release of a value no local is given.
    fn settle_unread_value(&mut self, field: Backed, verdict: Verdict) -> Settlement {
        match verdict {
            Verdict::Release(owned) => match self.file_displaced_field_value(field) {
                Claim::Granted(_) => Settlement::Released(owned),
                Claim::Held(_) | Claim::Withheld(_) => Settlement::HandedOn,
                Claim::Unproven(_) => Settlement::Unproven,
            },
            Verdict::Leave(why) => {
                let displaced = self
                    .releases
                    .withhold(field, Withheld::DisplacedFieldValue(why));
                self.honour(displaced);
                Settlement::Left(why)
            }
        }
    }

    /// File what became of the value `store` displaces.
    fn file_settlement(&mut self, store: &HirExpr, settlement: &Settlement) {
        let facts = match settlement {
            Settlement::Released(_) => displaced_released_site(),
            Settlement::HandedOn => displaced_handed_on_site(),
            Settlement::Unproven => displaced_leaked_site(LeakReason::DisplacedOwnerUnproven),
            Settlement::Left(why) => return self.file_value_left(store, *why),
        };
        self.file_displaced_store(DisplacedStore::of(store), &facts);
    }

    /// Offer the value a store abandoned to the locals that still read it.
    ///
    /// Offered, not given: only the first reader's claim is granted. Two locals
    /// reading the same field before the store (`let a = self.f; let b =
    /// self.f;`) reach one buffer, and a per-reader release would free it
    /// twice.
    fn offer_to_readers(&mut self, readers: Vec<FieldReader>) -> ReaderOffer {
        let mut offer = match readers.is_empty() {
            true => ReaderOffer::NoReader,
            false => ReaderOffer::NobodyTook,
        };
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
            match self
                .releases
                .claim(Backed::Local(reader.local), ReleasePlan::ByType)
            {
                Claim::Granted(_) => {
                    self.register_cleanup_in(reader.local, reader.scope);
                    offer = ReaderOffer::Taken;
                }
                Claim::Held(_) | Claim::Withheld(_) => offer = offer.spoken_for(),
                Claim::Unproven(_) => {}
            }
        }
        offer
    }

    /// Journal that the value `store` displaces was handed to readers none of
    /// which releases it.
    fn note_value_no_reader_took(&self, store: HirNodeId) {
        let at = ReleaseSite::Node {
            function: self.function,
            node: store,
        };
        note_name_release(
            at,
            Outcome::Declined(Blocker::NoReaderTookTheValue),
            "no local that read the displaced value can release it",
        );
    }

    /// File that `store` leaves the value it displaces, and the clause that
    /// declined it.
    fn file_value_left(&mut self, store: &HirExpr, why: Decline) {
        let facts = DisplacedLeft::of_field(why).facts();
        self.file_displaced_store(DisplacedStore::of(store), &facts);
        self.decisions.explain(store.id, why);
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
        if !place.receiver.is_readable_twice() {
            return Err(Decline::ImpureReceiver);
        }
        self.field_stores.displaced_by(
            place.receiver,
            place.origin,
            place.index,
            self.is_straight_line(),
        )?;
        let release = self.release_planned_for(place)?;
        Ok(OwnedField {
            index: place.index,
            ty: release.ty.clone(),
            cleanup: release.cleanup.clone(),
        })
    }

    /// The release the whole program allows for what a store into `place` displaces.
    /// A carried field has one only where a flag tells the values apart.
    fn release_planned_for(&self, place: FieldPlace<'_>) -> Result<&FieldRelease, Decline> {
        let plan = &self.tables.field_plan;
        let FieldPlace {
            receiver,
            index,
            origin,
        } = place;
        if !plan.is_carried(origin, index) {
            return plan.lookup(origin, index).ok_or(Decline::NotEligible);
        }
        match self.flag_of_carried_field(receiver, index) {
            Some(_) => plan
                .once_taken_over(origin, index)
                .ok_or(Decline::NotEligible),
            None => Err(Decline::Carried),
        }
    }

    /// `true` when the walk is in the body's own statement list.
    pub(in super::super) fn is_straight_line(&self) -> bool {
        self.exits.depth() == 1
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{FunctionId, HirNodeId, LocalId, ParamId, TypeId};
    use axle_hir_core::positions::FieldIndex;
    use axle_hir_core::ty::HirType;
    use axle_hir_core::verdict::{AccessBytes, ReleaseShape};

    use axle_hir::expr::{HirAssignExpr, HirCallExpr, HirCallTarget, HirFieldExpr};
    use axle_hir::stmt::HirStmtKind;

    use axle_sema_ownership::decide::ReleaseOwner;
    use axle_sema_ownership::ledger::Origin;

    use std::collections::HashSet;

    use super::*;
    use crate::hir_passes::memory::drop_insertion::fields::field_plan::FieldPlan;
    use crate::hir_passes::memory::drop_insertion::fields::store_rule::{
        BaseFields, FieldStoreRule,
    };
    use crate::hir_passes::memory::drop_insertion::ledger::release::FieldReaders;
    use crate::hir_passes::memory::drop_insertion::ledger::scope::{CleanupEntry, ScopeSerial};
    use crate::hir_passes::memory::drop_insertion::program::collectors::FieldHolder;
    use crate::hir_passes::memory::drop_insertion::test_support::with_field_plan;

    /// The first field of `self`.
    const FIRST_FIELD: RootedField = RootedField {
        holder: FieldHolder::SelfRecv,
        index: FieldIndex::new(0),
    };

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
                    index: FieldIndex::new(0),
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
            FieldIndex::new(0),
            FieldRelease {
                ty: HirType::String,
                cleanup: ReleaseShape::String,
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
                HirExprKind::Field(HirFieldExpr::new(
                    Box::new(self_recv()),
                    FieldIndex::new(0),
                    holder(),
                )),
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
            w.field_stores = constructor_of(holder());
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
            w.field_aliases.insert(FIRST_FIELD, readers);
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

    /// The node of the store that follows a branch store, apart from every
    /// other fixture node.
    const AFTER_BRANCH_STORE: HirNodeId = HirNodeId::new(7);

    /// A class the fixture's holder is a base of.
    const DERIVED: TypeId = TypeId::new(2);

    /// The field rule of a constructor of `class`, before any store.
    fn constructor_of(class: TypeId) -> FieldStoreRule {
        FieldStoreRule::Constructor {
            class,
            base_fields: BaseFields::MayHoldAValue,
            stored: HashSet::new(),
            reached: HashSet::new(),
        }
    }

    /// A constructor's first store into its own class's field displaces
    /// nothing, and says so: the store releases nothing.
    #[test]
    fn test_field_store_constructor_first_store_files_nothing_displaced() {
        with_field_plan(eligible(), |w| {
            open_scope(w);
            w.field_stores = constructor_of(holder());
            let first = store(self_recv(), other_value());
            assert_eq!(released_after(w, &first), 0);
            assert_eq!(verdict_of(w, &first), Some(ReleaseOwner::StoreReclaims));
        });
    }

    /// A store a branch made before leaves the top-level store unsure of what
    /// it displaces: a declared leak, not "nothing displaced".
    #[test]
    fn test_field_store_constructor_store_after_a_branch_store_is_a_declared_leak() {
        with_field_plan(eligible(), |w| {
            open_scope(w);
            w.field_stores = constructor_of(holder());
            open_scope(w);
            released_after(w, &store(self_recv(), other_value()));
            let _ = w.exits.close().expect("the branch scope is open");
            // Its own node, so the verdict read is this store's, not the branch's.
            let mut after = store(self_recv(), other_value());
            after.id = AFTER_BRANCH_STORE;
            assert_eq!(released_after(w, &after), 0);
            assert_eq!(
                verdict_of(w, &after),
                Some(ReleaseOwner::Leaked {
                    reason: LeakReason::DisplacedStoreUnplaced
                })
            );
        });
    }

    /// `super(..)` left a value in the field, and the first store after it displaces it.
    #[test]
    fn test_field_store_constructor_store_of_a_built_base_field_releases_what_super_left() {
        with_field_plan(eligible(), |w| {
            open_scope(w);
            w.field_stores = constructor_of(DERIVED);
            w.field_stores.record_base_built();
            assert_eq!(released_after(w, &store(self_recv(), other_value())), 1);
            assert_eq!(
                released_after(w, &store(self_recv(), other_value())),
                1,
                "the second store displaces the first one's value, once"
            );
        });
    }

    /// `super(..)` writes the base classes' fields and none of the class's own: the first
    /// store into one of those still displaces nothing.
    #[test]
    fn test_field_store_constructor_built_base_says_nothing_of_its_own_fields() {
        with_field_plan(eligible(), |w| {
            open_scope(w);
            w.field_stores = constructor_of(holder());
            w.field_stores.record_base_built();
            let first = store(self_recv(), other_value());
            assert_eq!(released_after(w, &first), 0);
            assert_eq!(verdict_of(w, &first), Some(ReleaseOwner::StoreReclaims));
        });
    }

    /// A store in a branch may not run, whatever `super(..)` left in the field.
    #[test]
    fn test_field_store_constructor_store_of_a_built_base_field_in_a_branch_releases_nothing() {
        with_field_plan(eligible(), |w| {
            open_scope(w);
            w.field_stores = constructor_of(DERIVED);
            w.field_stores.record_base_built();
            open_scope(w);
            assert_eq!(released_after(w, &store(self_recv(), other_value())), 0);
        });
    }

    /// No `super(..)` ran yet: nothing says whether the field holds a value.
    #[test]
    fn test_field_store_constructor_store_of_a_base_field_before_super_is_a_declared_leak() {
        with_field_plan(eligible(), |w| {
            open_scope(w);
            w.field_stores = constructor_of(DERIVED);
            let first = store(self_recv(), other_value());
            assert_eq!(released_after(w, &first), 0);
            assert_eq!(
                verdict_of(w, &first),
                Some(ReleaseOwner::Leaked {
                    reason: LeakReason::DisplacedStoreUnplaced
                })
            );
        });
    }

    #[test]
    fn test_field_store_constructor_releases_only_after_an_earlier_store() {
        with_field_plan(eligible(), |w| {
            open_scope(w);
            w.field_stores = constructor_of(holder());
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
            w.field_stores = constructor_of(holder());
            released_after(w, &store(self_recv(), other_value()));
            open_scope(w);
            assert_eq!(
                released_after(w, &store(self_recv(), other_value())),
                0,
                "whether the earlier store ran is not known inside a branch"
            );
        });
    }

    /// The object a constructor is given holds a value already, which the first store
    /// into it releases. That store says nothing about the object being built, whose
    /// own first store still displaces nothing.
    #[test]
    fn test_field_store_constructor_store_into_an_argument_releases_and_marks_nothing() {
        with_field_plan(eligible(), |w| {
            open_scope(w);
            w.field_stores = constructor_of(holder());
            let parent = expr(
                HirType::heap_owned_class(holder()),
                HirExprKind::Param(ParamId::new(1)),
            );
            assert_eq!(
                released_after(w, &store(parent, other_value())),
                1,
                "the argument was built before the constructor ran"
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
                HirExprKind::Field(HirFieldExpr::new(
                    Box::new(self_recv()),
                    FieldIndex::new(1),
                    holder(),
                )),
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
        with_field_plan(
            eligible().with_accessor_of(holder(), FieldIndex::new(0)),
            |w| {
                open_scope(w);
                assert_eq!(released_after(w, &store(self_recv(), call_value())), 1);
            },
        );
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
        with_field_plan(
            eligible().with_accessor_of(holder(), FieldIndex::new(0)),
            |w| {
                open_scope(w);
                assert_eq!(released_after(w, &store(self_recv(), other_value())), 1);
            },
        );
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
            w.field_aliases.insert(FIRST_FIELD, readers);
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
