//! Which candidate a place names, and which of its slots an expression reads,
//! writes, projects or empties.
//!
//! Entry: any expression of a body under proof. Exit: the candidate it names
//! and what is left of it to visit, or `None` when it names no candidate: the
//! scan then judges it as any other expression.

use axle_hir_core::verdict::FieldSlot;

use axle_hir::expr::{HirAssignExpr, HirExpr, HirExprKind, HirLValue};

use super::{OwnershipScan, Place};

/// `arr[i].f`, `arr[i].f.g`: a field read through a slot of a candidate.
pub(in super::super) struct ProjectedElement<'e> {
    /// The candidate.
    pub(in super::super) place: Place,
    /// The slot's index.
    pub(in super::super) index: &'e HirExpr,
    /// What the read leaves in the reader's hands.
    pub(super) handed_out: HandedOut,
}

/// What a field read hands its reader.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum HandedOut {
    /// A value of its own, read from the slot again at every use.
    Copy,
    /// A pointer into the slot's object, which a release of it would dangle.
    Storage,
}

impl OwnershipScan<'_> {
    /// The candidate place an expression names outright, if any.
    pub(in super::super) fn place(&self, expr: &HirExpr) -> Option<Place> {
        match &expr.peel_transparent().kind {
            HirExprKind::Local(id) => {
                let itself = Place::Local(*id);
                let walked = self.walks.get(id).copied();
                walked.or_else(|| self.candidates.contains(&itself).then_some(itself))
            }
            HirExprKind::Field(fe) => {
                let place = Place::Field(FieldSlot {
                    origin: fe.origin,
                    index: fe.index,
                });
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

    /// The index of the slot whose task `expr` waits on.
    pub(super) fn waited_slot<'e>(&self, expr: &'e HirExpr) -> Option<&'e HirExpr> {
        let handle = expr.waited_handle()?;
        self.element_read(handle).map(|(_, idx)| idx)
    }

    /// The candidate whose slot a `drop` of `operand` empties, asked with the
    /// predicate `bindings::explicit_free` clears on: the index is then made of
    /// names and literals, which leaves nothing to visit.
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

    /// The read `expr` makes of a field of a candidate's slot object, at any depth: what
    /// the fields on the way name is used and dropped inside the expression.
    pub(in super::super) fn projected_element<'e>(
        &self,
        expr: &'e HirExpr,
    ) -> Option<ProjectedElement<'e>> {
        let (HirExprKind::Field(field) | HirExprKind::SafeField(field)) = &expr.kind else {
            return None;
        };
        let (place, idx) = match self.projected_element(&field.receiver) {
            Some(outer) => (outer.place, outer.index),
            None => self.element_read(&field.receiver)?,
        };
        // `can_carry_storage` already includes `names_heap_storage`, and adds a
        // struct value, which can carry the pointers its own fields hold: the
        // same reading a fresh struct literal is judged by.
        let handed_out = match expr.ty.can_carry_storage() {
            true => HandedOut::Storage,
            false => HandedOut::Copy,
        };
        Some(ProjectedElement {
            place,
            index: idx,
            handed_out,
        })
    }
}
