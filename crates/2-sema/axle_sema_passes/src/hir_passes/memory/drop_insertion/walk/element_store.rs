//! Releasing the object an element store overwrites.
//!
//! Entry: a statement-position `arr[i] = <fresh unique owner>` whose array place
//! the reclaim proof cleared (`elements/element_reclaim.rs`). Exit: the value is
//! evaluated into a temp, the displaced object is released through the same
//! `ReclaimSlot` the collection mutators use, and the store then writes the
//! temp. Nothing here decides ownership — the proof did, and this reads it.
//!
//! A slot of `Shared<T>` handles needs no proof of the array: every store into it
//! brings a count, and whoever reads the handle out takes one more.
//!
//! # Why the value is evaluated first
//!
//! The release must not run before the store's own value. A `new Big()` is a
//! raising site, and its unwind edge replays the array's teardown: with the slot
//! already freed and not yet overwritten, that replay would free the same object
//! a second time. Materialising the value into a temp puts every raising
//! evaluation **before** the release, so the unwind edge always sees a slot that
//! still owns what it holds. The store that follows the release is a pointer
//! write and cannot raise.
//!
//! # Why the index must be re-evaluable
//!
//! `ReclaimSlot` addresses `receiver[idx]` itself, so the index expression is
//! evaluated a second time. A literal, a local or a parameter read is the same
//! value both times, and so is arithmetic over those (`i % n`); a call or an
//! element read may not be, and would release a slot the store then leaves
//! dangling. The insertion refuses those, and the proof already refuses an
//! index that reads the array.
//!
//! # Why an unwritten slot is safe to probe
//!
//! `ReclaimSlot` null-skips the slot it reads, which is sound only because the
//! buffer's slots are either live or null. That is the allocation's own stamp:
//! every `new T[n]` is zeroed (`HirNewArray::data_init`) unless `unzeroed_alloc`
//! proved a scalar element fully written, and an element that owns something is
//! never proven that way. A literal buffer writes every slot. Neither half
//! re-derives the other.
//!
//! A struct slot has no pointer to test, and rests on the same zeroing from the
//! other side: an unwritten slot is a struct of null handles, which its
//! destructor skips field by field.

use std::mem;

use axle_common::Mutability;
use axle_diagnostics::Span;
use axle_hir_core::ids::TypeId;
use axle_hir_core::stamp::Stamped;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::{
    AccessBytes, ArrayElementCleanup, BoundsCheckPolicy, ElementOwnership, HirLenSource,
    IndexSignedness, LeakReason, SlotOwnership,
};

use axle_hir::build::{refresh_subtree_ids, NodeBuilder};
use axle_hir::expr::{HirExpr, HirExprKind, HirIndexExpr, HirLValue};
use axle_hir::stmt::{HirStmt, HirStmtKind, HirVariableDecl};

use super::site_decision::DisplacedStore;
use super::walker::Walker;
use crate::hir_passes::memory::drop_insertion::decision::facts::{
    displaced_leaked_site, displaced_released_site,
};

/// The slot a store writes, as the store addresses it.
#[derive(Clone, Copy)]
struct StoredSlot<'a> {
    receiver: &'a HirExpr,
    index: &'a HirExpr,
    index_signedness: IndexSignedness,
    check: Stamped<BoundsCheckPolicy>,
    len_source: HirLenSource,
}

impl<'a> StoredSlot<'a> {
    fn of(target: &'a HirLValue) -> Option<Self> {
        let HirLValue::Index {
            receiver,
            idx,
            idx_signedness,
            check,
            len_source,
            ..
        } = target
        else {
            return None;
        };
        Some(Self {
            receiver,
            index: idx,
            index_signedness: *idx_signedness,
            check: *check,
            len_source: *len_source,
        })
    }

    /// Whether addressing the slot a second time reaches the same one. A computed index
    /// does as long as reading it is arithmetic over names and literals.
    fn is_readable_twice(self) -> bool {
        re_evaluable(self.receiver) && (re_evaluable(self.index) || self.index.is_pure_arith_leaf())
    }
}

/// The name a hoisted element value carries. Only an id-derived tag: locals are
/// addressed by id, the name exists for a diagnostic or a dump.
const ELEMENT_TEMP: &str = "__elem_reclaim";

impl Walker<'_> {
    /// Release the object `store` displaces, when the reclaim proof cleared the
    /// array place and the value is one the per-slot walk can release.
    pub(in super::super) fn reclaim_element_store(
        &mut self,
        store: &mut HirExpr,
        span: Span,
        out: &mut Vec<HirStmt>,
    ) {
        let store_site = DisplacedStore::of(store);
        let HirExprKind::Assign(assign) = &mut store.kind else {
            return;
        };
        let Some(slot) = StoredSlot::of(&assign.target) else {
            return;
        };
        // The displaced object is whatever the slot was declared to hold; the stored
        // value's type answers only for a receiver that spells no element.
        let slot_ty = slot_element_type(&slot.receiver.ty)
            .cloned()
            .unwrap_or_else(|| assign.value.ty.clone());

        let cleanup = match self.displaced_element_cleanup(slot, &slot_ty) {
            Ok(cleanup) => cleanup,
            Err(reason) => {
                let left = displaced_leaked_site(reason);
                return self.file_displaced_store(store_site, &left);
            }
        };
        self.file_displaced_store(store_site, &displaced_released_site());

        // The value first: see the module docs.
        out.push(self.evaluate_ahead(&mut assign.value, span));
        out.push(self.release_of_slot(slot, slot_ty, cleanup, span));
    }

    /// The release the object in `slot` is owed, or why the store leaves it.
    fn displaced_element_cleanup(
        &self,
        slot: StoredSlot<'_>,
        slot_ty: &HirType,
    ) -> Result<ArrayElementCleanup, LeakReason> {
        let cleanup = self
            .slot_cleanup(slot.receiver, slot_ty)
            .ok_or(LeakReason::DisplacedOwnerUnproven)?;
        if !self.slot_owns_what_it_holds(slot.receiver, slot_ty) {
            return Err(LeakReason::DisplacedValueShared);
        }
        if !slot.is_readable_twice() {
            return Err(LeakReason::DisplacedStoreUnplaced);
        }
        Ok(cleanup)
    }

    /// How a slot declared `slot_ty` is released, `None` when the per-slot walk has no
    /// release for that kind. The evidence granted here names the shape only:
    /// [`Self::slot_owns_what_it_holds`] is what licenses the release.
    fn slot_cleanup(&self, receiver: &HirExpr, slot_ty: &HirType) -> Option<ArrayElementCleanup> {
        if let Some(trait_id) = self.slot_trait_id(receiver) {
            return Some(ArrayElementCleanup::TraitObject(trait_id));
        }
        let owned_slots = ElementOwnership {
            buffers: SlotOwnership::Owned,
            ..ElementOwnership::owns_objects()
        };
        let cleanup = self.tables.slots().cleanup_of(slot_ty, owned_slots);
        matches!(
            &cleanup,
            ArrayElementCleanup::DtorThenFree(_)
                | ArrayElementCleanup::TraitObject(_)
                | ArrayElementCleanup::RefcountDec(..)
                | ArrayElementCleanup::WeakDec
                | ArrayElementCleanup::ValueDtor(_)
                | ArrayElementCleanup::FreeBuffer
        )
        .then_some(cleanup)
    }

    /// Declare a temp holding `value`, and leave a read of it in its place.
    fn evaluate_ahead(&mut self, value: &mut Box<HirExpr>, span: Span) -> HirStmt {
        let ty = value.ty.clone();
        let local = self
            .minter
            .fresh(|_| ELEMENT_TEMP.to_string(), ty.clone(), span);
        let read = self.build_expr(span, ty.clone(), HirExprKind::Local(local));
        let evaluated = mem::replace(value, Box::new(read));
        HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local,
                name: ELEMENT_TEMP.to_string(),
                ty,
                init: Some(*evaluated),
                mutability: Mutability::Immutable,
            }),
            span,
        )
    }

    /// The statement releasing what `slot` holds, through a fresh copy of its addressing.
    fn release_of_slot(
        &mut self,
        slot: StoredSlot<'_>,
        slot_ty: HirType,
        cleanup: ArrayElementCleanup,
        span: Span,
    ) -> HirStmt {
        let mut receiver = slot.receiver.clone();
        let mut index = slot.index.clone();
        refresh_subtree_ids(&mut receiver, self.ids);
        refresh_subtree_ids(&mut index, self.ids);
        let place = self.build_expr(
            span,
            slot_ty,
            HirExprKind::Index(HirIndexExpr {
                receiver: Box::new(receiver),
                idx: Box::new(index),
                idx_signedness: slot.index_signedness,
                check: slot.check,
                len_source: slot.len_source,
                bytes: AccessBytes::default(),
            }),
        );
        HirStmt::new(HirStmtKind::ReclaimSlot { place, cleanup }, span)
    }

    /// The trait a slot's declared element type names, when it names one.
    ///
    /// The element type is the only static fact about what the slot holds; the
    /// object in it may be any declarer, so the release must be the trait's
    /// run-time dispatch.
    fn slot_trait_id(&self, receiver: &HirExpr) -> Option<TypeId> {
        slot_element_type(&receiver.ty)
            .and_then(HirType::peel_class_id)
            .filter(|id| self.tables.trait_ids.contains(id))
    }

    /// Whether a store into a slot of `receiver`, declared `slot_ty`, may release what
    /// the slot holds: a counted handle always, another value when the reclaim proof
    /// cleared the array.
    fn slot_owns_what_it_holds(&self, receiver: &HirExpr, slot_ty: &HirType) -> bool {
        slot_ty.is_strong_refcounted() || self.element_place_owned(receiver)
    }

    /// `true` when the reclaim proof cleared the array place `receiver` names.
    fn element_place_owned(&self, receiver: &HirExpr) -> bool {
        match &receiver.peel_transparent().kind {
            HirExprKind::Local(id) => self.element_reclaim_locals.owns(*id),
            HirExprKind::Field(field) => self
                .tables
                .element_fields
                .owns_field(field.origin, field.index),
            _ => false,
        }
    }
}

/// The element type an array-shaped receiver declares, whether the array is
/// spelled bare (`T[]`) or behind an ownership wrapper.
fn slot_element_type(ty: &HirType) -> Option<&HirType> {
    match ty {
        HirType::Array { .. } => ty.array_element(),
        other => other.peel_pointer().and_then(HirType::array_element),
    }
}

/// Re-reading has no effect: a literal, a local, a parameter, or a field chain
/// over one. It admits the integer literals an element index is written with,
/// and has no array-index arm, unlike `field_store`'s `is_pure_place`.
fn re_evaluable(expr: &HirExpr) -> bool {
    match &expr.kind {
        HirExprKind::Field(field) => re_evaluable(&field.receiver),
        HirExprKind::SafeField(field) => re_evaluable(&field.receiver),
        HirExprKind::Cast(cast) => re_evaluable(&cast.expr),
        HirExprKind::IntLiteral(_)
        | HirExprKind::SelfExpr
        | HirExprKind::Param(_)
        | HirExprKind::Local(_) => true,
        _ => false,
    }
}
