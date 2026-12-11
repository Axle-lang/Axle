//! Releasing the object an element store overwrites.
//!
//! Entry: a statement-position `arr[i] = <fresh unique owner>` whose array place
//! the reclaim proof cleared (`elements/element_reclaim.rs`). Exit: the value is
//! evaluated into a temp, the displaced object is released through the same
//! `ReclaimSlot` the collection mutators use, and the store then writes the
//! temp. Nothing here decides ownership — the proof did, and this reads it.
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
use axle_hir_core::ty::ElementClassFacts;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::{
    AccessBytes, ArrayElementCleanup, ElementOwnership, LeakReason, SlotOwnership,
};

use axle_hir::build::{refresh_subtree_ids, NodeBuilder};
use axle_hir::expr::{HirExpr, HirExprKind, HirIndexExpr, HirLValue};
use axle_hir::stmt::{HirStmt, HirStmtKind, HirVariableDecl};

use super::site_decision::DisplacedStore;
use super::walker::Walker;
use crate::hir_passes::memory::drop_insertion::decision::facts::{
    displaced_leaked_site, displaced_released_site,
};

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
        let HirLValue::Index {
            receiver,
            idx,
            idx_signedness,
            check,
            len_source,
            ..
        } = &assign.target
        else {
            return;
        };

        let value_ty = assign.value.ty.clone();

        // The cleanup follows the **slot's declared element type** where the
        // receiver names one: the displaced object is whatever the slot held.
        // A `Trait[]` needs the array's own dispatch; a `Shared<U>[]` slot
        // owes a decrement, which is the balance of the count its store took.
        // The stored value's type is the fallback when the receiver spells no
        // element. The evidence granted here names the shape only: the reclaim
        // proof below is what licenses the release, for an inner buffer as for
        // an object.
        let slot_ty = slot_element_type(&receiver.ty)
            .cloned()
            .unwrap_or_else(|| value_ty.clone());
        let cleanup = match self.slot_trait_id(receiver) {
            Some(trait_id) => ArrayElementCleanup::TraitObject(trait_id),
            None => ArrayElementCleanup::classify_with_facts(
                &slot_ty,
                ElementClassFacts {
                    has_dtor: |class| self.tables.destructors.contains(&class),
                    is_trait: |id| self.tables.trait_ids.contains(&id),
                    is_heap_class: |id| self.is_heap_class(id),
                    is_struct_value: |id| self.tables.struct_values.contains(&id),
                },
                ElementOwnership {
                    buffers: SlotOwnership::Owned,
                    ..ElementOwnership::owns_objects()
                },
            ),
        };
        if !matches!(
            &cleanup,
            ArrayElementCleanup::DtorThenFree(_)
                | ArrayElementCleanup::TraitObject(_)
                | ArrayElementCleanup::RefcountDec(..)
                | ArrayElementCleanup::WeakDec
                | ArrayElementCleanup::ValueDtor(_)
                | ArrayElementCleanup::FreeBuffer
        ) {
            // The per-slot walk has no release for this element kind.
            return self.leave_displaced_element(store_site, LeakReason::DisplacedOwnerUnproven);
        }

        // A computed index is read twice like a named one, as long as reading
        // it is arithmetic over names and literals and nothing else.
        let index_reads_twice = re_evaluable(idx) || idx.is_pure_arith_leaf();
        if !self.element_place_owned(receiver) {
            return self.leave_displaced_element(store_site, LeakReason::DisplacedValueShared);
        }
        if !re_evaluable(receiver) || !index_reads_twice {
            return self.leave_displaced_element(store_site, LeakReason::DisplacedStoreUnplaced);
        }
        self.file_displaced_store(store_site, &displaced_released_site());

        // The value first — see the module docs.
        let local = self
            .minter
            .fresh(|_| ELEMENT_TEMP.to_string(), value_ty.clone(), span);
        let read = self.build_expr(span, value_ty.clone(), HirExprKind::Local(local));
        let init = mem::replace(&mut assign.value, Box::new(read));
        out.push(HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local,
                name: ELEMENT_TEMP.to_string(),
                ty: value_ty.clone(),
                init: Some(*init),
                mutability: Mutability::Immutable,
            }),
            span,
        ));

        // Then the release, addressed at the same slot through a fresh copy of
        // the store's addressing.
        let mut slot_receiver = (**receiver).clone();
        let mut slot_index = (**idx).clone();
        refresh_subtree_ids(&mut slot_receiver, self.ids);
        refresh_subtree_ids(&mut slot_index, self.ids);
        let place = self.build_expr(
            span,
            slot_ty,
            HirExprKind::Index(HirIndexExpr {
                receiver: Box::new(slot_receiver),
                idx: Box::new(slot_index),
                idx_signedness: *idx_signedness,
                check: *check,
                len_source: *len_source,
                bytes: AccessBytes::default(),
            }),
        );
        out.push(HirStmt::new(
            HirStmtKind::ReclaimSlot { place, cleanup },
            span,
        ));
    }

    /// The trait a slot's declared element type names, when it names one.
    ///
    /// The element type is the only static fact about what the slot holds; the
    /// object in it may be any implementer, so the release must be the trait's
    /// run-time dispatch.
    fn slot_trait_id(&self, receiver: &HirExpr) -> Option<TypeId> {
        slot_element_type(&receiver.ty)
            .and_then(HirType::peel_class_id)
            .filter(|id| self.tables.trait_ids.contains(id))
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

impl Walker<'_> {
    /// A store whose displaced element this walk cannot release: the value it
    /// overwrites is declared leaked, for `reason`.
    fn leave_displaced_element(&mut self, store: DisplacedStore, reason: LeakReason) {
        self.file_displaced_store(store, &displaced_leaked_site(reason));
    }
}
