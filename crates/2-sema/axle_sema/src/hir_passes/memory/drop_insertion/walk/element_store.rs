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
//! value both times; a call or an element read may not be, and would release a
//! slot the store then leaves dangling. The insertion refuses those, and the
//! proof already refuses an index that reads the array.
//!
//! # Why an unwritten slot is safe to probe
//!
//! `ReclaimSlot` null-skips the slot it reads, which is sound only because the
//! buffer's slots are either live or null. That is the allocation's own stamp:
//! `hir_analyses::alloc_routing` zeroes a `malloc<T>(n)` whose element carries a
//! per-slot teardown (`HirMallocArray::zero_data`), and the proof admits only
//! element shapes that classification answers `DtorThenFree` — the same
//! population. A literal buffer writes every slot. Neither half re-derives the
//! other.

use std::mem;

use axle_common::Mutability;
use axle_diagnostics::Span;
use axle_hir::{
    refresh_subtree_ids, AccessBytes, ArrayElementCleanup, ElementOwnership, HirExpr, HirExprKind,
    HirIndexExpr, HirLValue, HirStmt, HirStmtKind, HirType, HirVariableDecl, NodeBuilder, TypeId,
};

use axle_hir_facts::place::alias::peel_transparent;

use super::walker::Walker;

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
        if !self.element_place_owned(receiver) || !re_evaluable(receiver) || !re_evaluable(idx) {
            return;
        }
        let value_ty = assign.value.ty.clone();
        // Only a release the per-slot walk already knows how to run. A refcount
        // decrement or a borrowed slot is somebody else's balance, and `None`
        // owes nothing.
        //
        // The cleanup follows the **slot's declared element type**, not the
        // value being stored: a `dyn Trait[]` may hold a different implementer
        // in the slot it displaces, so only the run-time dispatch named by the
        // array's trait can release it. The concrete-class shape is read off
        // the value, as before — the object being displaced is the one the
        // value's type describes on every path the proof admits.
        let (cleanup, slot_ty) = match self.slot_trait_id(receiver) {
            Some(trait_id) => (
                ArrayElementCleanup::TraitObject(trait_id),
                slot_element_type(&receiver.ty)
                    .cloned()
                    .unwrap_or_else(|| value_ty.clone()),
            ),
            None => (
                ArrayElementCleanup::classify(
                    &value_ty,
                    |class| self.destructors.contains(&class),
                    ElementOwnership::owns_objects(),
                ),
                value_ty.clone(),
            ),
        };
        if !matches!(
            &cleanup,
            ArrayElementCleanup::DtorThenFree(_) | ArrayElementCleanup::TraitObject(_)
        ) {
            return;
        }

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
            .filter(|id| self.trait_ids.contains(id))
    }

    /// `true` when the reclaim proof cleared the array place `receiver` names.
    fn element_place_owned(&self, receiver: &HirExpr) -> bool {
        match &peel_transparent(receiver).kind {
            HirExprKind::Local(id) => self.element_reclaim_locals.owns(*id),
            HirExprKind::Field(field) => self.element_fields.owns_field(field.origin, field.index),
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
/// over one. Mirrors `field_store`'s `is_pure_place`, widened by the literals an
/// index — rather than a place's receiver — is written with.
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
