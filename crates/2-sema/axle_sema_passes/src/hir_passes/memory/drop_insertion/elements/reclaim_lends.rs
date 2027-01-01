//! The uses of a candidate the reclaim proof clears without following them:
//! a scalar read or written through a buffer one of its elements holds, and the
//! whole array lent to a callee that keeps nothing.
//!
//! Entry: one expression of the body [`OwnershipScan`] is walking. Exit: the
//! operands still owed a visit. Both uses end inside the expression that makes
//! them, so no view of a slot outlives it for a later store to dangle.
//!
//! What runs during the lend is another matter. The array of a field can be reached twice:
//!
//! ```text
//!  look(shelf.cells, mut shelf)         fn look(cells : Cell[], mut shelf : Shelf)
//!        │              │                   let first = cells[0];
//!        └── the array  └── its holder      shelf.cells[0] = new Cell(2);   releases `first`
//!                                           return first.value;             reads it
//! ```
//!
//! So a lend of objects is noted with the bodies it runs ([`LentObjects`]), and the caller of
//! the proof asks whether one of them may replace what it was lent.

use std::ptr;

use axle_hir_core::ids::FunctionId;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::FieldSlot;

use axle_hir::expr::{HirCallExpr, HirExpr, HirExprKind, HirLValue};
use axle_hir::visitor::{walk_hir_expr, HirVisit};

use super::lent_array_params::CallRuns;
use super::reclaim_proof::{OwnershipScan, Place};

/// The objects of an array field, in the hands of `callee` for the length of a call.
pub(super) struct LentObjects {
    pub(super) field: FieldSlot,
    pub(super) callee: FunctionId,
}

impl OwnershipScan<'_> {
    /// `Some((place, slot index, inner index))` when `expr` reads a scalar
    /// **through** a buffer one of a candidate's elements holds —
    /// `arr[i].buf[k]`, `arr[i].buf.length`, or the slot's own buffer in a
    /// `T[][]`, `arr[i][k]`, `arr[i].length`. The buffer's address is used and
    /// dropped inside the expression, so no view of it is left to dangle.
    pub(super) fn scalar_through_element_buffer<'e>(
        &self,
        expr: &'e HirExpr,
    ) -> Option<(Place, &'e HirExpr, Option<&'e HirExpr>)> {
        let through = expr.scalar_read_through_buffer()?;
        let (place, idx) = self.slot_holding(through.buffer)?;
        Some((place, idx, through.index))
    }

    /// The slot `buffer` is read out of: its own in a `T[][]`, or the one of the element
    /// whose field it is.
    fn slot_holding<'e>(&self, buffer: &'e HirExpr) -> Option<(Place, &'e HirExpr)> {
        match self.projected_element(buffer) {
            Some(read) => Some((read.place, read.index)),
            None => self.element_read(buffer),
        }
    }

    /// `Some((slot index, inner index))` when `lvalue` writes a scalar into a buffer one
    /// of a candidate's elements holds — `arr[i].buf[k] = …`, or `arr[i][k] = …` in a
    /// `T[][]`. The buffer stays where it is; one of its scalars changes, and nothing
    /// names it past the store.
    pub(super) fn scalar_write_through_element_buffer<'e>(
        &self,
        lvalue: &'e HirLValue,
    ) -> Option<(&'e HirExpr, &'e HirExpr)> {
        let through = lvalue.scalar_write_into_buffer()?;
        let (_, slot_idx) = self.slot_holding(through.buffer)?;
        Some((slot_idx, through.index?))
    }

    /// The positions of `call` that lend a candidate's whole buffer to a callee that keeps
    /// nothing of it (`LentArrayParams::lends`). A launch is walked as any other read.
    ///
    /// A result that may name an object of the buffer (`let n = first(arr)`) ends the
    /// lend: a later store into the slot would release the object `n` still names.
    fn whole_arrays_lent(&self, call: &HirCallExpr, result_ty: &HirType) -> Vec<usize> {
        let named = self
            .callees
            .facts
            .arguments_named_by_result(call, result_ty);
        let may_be_the_result = |arg: &HirExpr| named.iter().any(|named| ptr::eq(*named, arg));
        let is_lent = |position: usize| {
            self.lent_arrays
                .lends(self.callees, call, position, CallRuns::ToItsEnd)
        };

        let mut lent = Vec::new();
        for (position, arg) in call.args.iter().enumerate() {
            if self.place(arg).is_some() && is_lent(position) && !may_be_the_result(arg) {
                lent.push(position);
            }
        }
        lent
    }

    /// Note each body that holds the objects of the field `array` while `call` runs. One that
    /// no table names may replace them, so it refuses the field. A local array needs no note:
    /// no other body releases one of its objects.
    fn note_lent_objects(&mut self, call: &HirCallExpr, array: &HirExpr) {
        let Some(Place::Field(field)) = self.place(array) else {
            return;
        };
        let Some(bodies) = self.callees.every_body_run_by(&call.target) else {
            return self.reject(Place::Field(field));
        };
        let lent = bodies
            .into_iter()
            .map(|callee| LentObjects { field, callee });
        self.lent.extend(lent);
    }

    /// Walk what `expr` holds, stepping over an array lent whole to a call —
    /// [`Self::whole_arrays_lent`]. Every other operand is walked as it
    /// would be.
    ///
    /// A task reads what it was handed until it is awaited, so a launch lends
    /// nothing: a store that ran meanwhile would release an object the task holds.
    pub(super) fn walk_operands(&mut self, expr: &HirExpr) {
        if let HirExprKind::Spawn(launch) = &expr.kind {
            return walk_hir_expr(self, &launch.call);
        }
        let HirExprKind::Call(call) = &expr.kind else {
            return walk_hir_expr(self, expr);
        };
        let lent = self.whole_arrays_lent(call, &expr.ty);
        // A lend names its callee, so the target holds no expression to walk.
        if lent.is_empty() {
            return walk_hir_expr(self, expr);
        }
        for (position, arg) in call.args.iter().enumerate() {
            match lent.contains(&position) {
                true => self.note_lent_objects(call, arg),
                false => self.visit_expr(arg),
            }
        }
    }
}
