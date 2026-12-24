//! Which candidate a place names, and which of its slots an expression reads,
//! writes, projects or empties.
//!
//! Entry: any expression of a body under proof. Exit: the candidate it names
//! and what is left of it to visit, or `None` when it names no candidate: the
//! scan then judges it as any other expression.

use axle_hir::expr::{HirAssignExpr, HirExpr, HirExprKind, HirLValue};

use super::{OwnershipScan, Place};

impl OwnershipScan<'_> {
    /// The candidate place an expression names outright, if any.
    pub(in super::super) fn place(&self, expr: &HirExpr) -> Option<Place> {
        match &expr.peel_transparent().kind {
            HirExprKind::Local(id) => self
                .candidates
                .contains(&Place::Local(*id))
                .then_some(Place::Local(*id)),
            HirExprKind::Field(fe) => {
                let place = Place::Field {
                    origin: fe.origin,
                    index: fe.index,
                };
                self.candidates.contains(&place).then_some(place)
            }
            _ => None,
        }
    }

    /// `Some((place, index))` when `expr` reads one slot of a candidate.
    pub(in super::super) fn element_read<'e>(
        &self,
        expr: &'e HirExpr,
    ) -> Option<(Place, &'e HirExpr)> {
        let HirExprKind::Index(index) = &expr.kind else {
            return None;
        };
        self.place(&index.receiver)
            .map(|place| (place, &*index.idx))
    }

    /// The candidate whose slot a `drop` of `operand` empties, asked with the
    /// predicate `bindings::explicit_free` clears on: the index is then a
    /// literal or a bare name, which has nothing left to visit.
    pub(super) fn emptied_slot(&self, operand: &HirExpr) -> Option<Place> {
        let HirExprKind::Index(slot) = &operand.kind else {
            return None;
        };
        match slot.names_a_stable_slot() {
            true => self.place(&slot.receiver),
            false => None,
        }
    }

    /// `Some((place, assign))` when `expr` stores into one slot of a candidate.
    pub(super) fn element_store<'e>(
        &self,
        expr: &'e HirExpr,
    ) -> Option<(Place, &'e HirAssignExpr)> {
        let HirExprKind::Assign(assign) = &expr.kind else {
            return None;
        };
        let HirLValue::Index { receiver, .. } = &assign.target else {
            return None;
        };
        self.place(receiver).map(|place| (place, assign))
    }

    /// The index of a write target that addresses one slot of a candidate, in
    /// which case the receiver is the store, not a read.
    pub(super) fn store_target_index<'e>(&self, lvalue: &'e HirLValue) -> Option<&'e HirExpr> {
        let HirLValue::Index { receiver, idx, .. } = lvalue else {
            return None;
        };
        self.place(receiver).is_some().then_some(idx)
    }

    /// `Some(index)` when `lvalue` writes one field **through** a slot object
    /// (`arr[i].v = …`). The object stays in its slot; only one of its fields is
    /// written, which names nothing here.
    pub(super) fn field_write_through_element<'e>(
        &self,
        lvalue: &'e HirLValue,
    ) -> Option<&'e HirExpr> {
        let HirLValue::Field { receiver, .. } = lvalue else {
            return None;
        };
        self.element_read(receiver).map(|(_, idx)| idx)
    }

    /// `Some((place, index, names_storage))` when `expr` reads one field of a
    /// candidate's slot object. A scalar field is a copied value re-read from
    /// the slot at every use; a field that names storage hands out a pointer the
    /// release would dangle, so the caller refuses it.
    pub(in super::super) fn projected_element<'e>(
        &self,
        expr: &'e HirExpr,
    ) -> Option<(Place, &'e HirExpr, bool)> {
        let (HirExprKind::Field(field) | HirExprKind::SafeField(field)) = &expr.kind else {
            return None;
        };
        let (place, idx) = self.element_read(&field.receiver)?;
        // `can_carry_storage` already includes `names_heap_storage`, and adds a
        // struct value, which can carry the pointers its own fields hold: the
        // same reading a fresh struct literal is judged by.
        let view = expr.ty.can_carry_storage();
        Some((place, idx, view))
    }
}
