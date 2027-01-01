//! The uses of a candidate the reclaim proof clears without following them:
//! a scalar read or written through a buffer one of its elements holds, and the
//! whole array, or one of its objects, lent to a callee that keeps nothing.
//!
//! Entry: one expression of the body [`OwnershipScan`] is walking. Exit: the
//! operands still owed a visit. Each use ends inside the expression that makes
//! it, so no view of a slot outlives it for a later store to dangle.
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
//! the proof asks whether one of them may replace what it was lent. An object taken out of its
//! slot is in hand while the arguments after it are evaluated, so the bodies those run are
//! noted with the callee ([`OperandRuns`]).

use std::ptr;

use axle_hir_core::ids::FunctionId;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::FieldSlot;

use axle_hir::expr::{HirCallExpr, HirCallTarget, HirExpr, HirExprKind, HirLValue};
use axle_hir::visitor::{walk_hir_expr, HirVisit};

use super::lent_array_params::CallRuns;
use super::operand_runs::OperandRuns;
use super::reclaim_proof::{OwnershipScan, Place};

/// The objects of an array field, in use while `callee` runs.
pub(super) struct LentObjects {
    pub(super) field: FieldSlot,
    pub(super) callee: FunctionId,
}

/// What one argument lends of a candidate.
#[derive(Clone, Copy)]
enum Lend<'e> {
    /// The whole array.
    Array(Place),
    /// The object in the slot at `index`, or a part of it.
    Object { place: Place, index: &'e HirExpr },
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

    /// What the argument at `position` of `call` lends of a candidate, `None` when the callee
    /// may keep some of it. A launch is walked as any other read.
    fn lend_by<'e>(
        &self,
        call: &'e HirCallExpr,
        position: usize,
        result_ty: &HirType,
    ) -> Option<Lend<'e>> {
        let arg = call.args.get(position)?;
        if let Some((place, index)) = self.slot_holding(arg) {
            let facts = self.callees.facts;
            let is_lent = facts.lends_arg(&call.target, position, result_ty);
            return is_lent.then_some(Lend::Object { place, index });
        }
        let place = self.place(arg)?;
        let is_lent = self.is_array_lent(call, position, result_ty);
        is_lent.then_some(Lend::Array(place))
    }

    /// Whether the callee keeps nothing of the array at `position`
    /// (`LentArrayParams::lends`).
    ///
    /// A result that may name an object of the buffer (`let n = first(arr)`) ends the
    /// lend: a later store into the slot would release the object `n` still names.
    fn is_array_lent(&self, call: &HirCallExpr, position: usize, result_ty: &HirType) -> bool {
        let facts = self.callees.facts;
        let named = facts.arguments_named_by_result(call, result_ty);
        let array = &call.args[position];
        let may_be_the_result = named.iter().any(|named| ptr::eq(*named, array));
        let runs = CallRuns::ToItsEnd;
        !may_be_the_result && self.lent_arrays.lends(self.callees, call, position, runs)
    }

    /// Note each body a call to `target` may run while an object of `place` is in use. One
    /// that no table names may replace the object, so it refuses a field. A local array needs
    /// no note: no other body releases one of its objects.
    fn note_lent_objects(&mut self, place: Place, target: &HirCallTarget) {
        let Place::Field(field) = place else {
            return;
        };
        match self.callees.every_body_run_by(target) {
            Some(bodies) => self.note_bodies_in_reach(field, bodies),
            None => self.reject(place),
        }
    }

    /// Note what `later`, the arguments evaluated after a slot of `place` was read, run
    /// while its object is in hand. They stand in this body, so a store of theirs refuses a
    /// local array as well.
    fn note_later_arguments(&mut self, place: Place, later: &[HirExpr]) {
        let bodies = OperandRuns::bodies_run_by(later, self.callees);
        match (bodies, place) {
            (Some(bodies), Place::Field(field)) => self.note_bodies_in_reach(field, bodies),
            (Some(_), Place::Local(_)) => {}
            (None, place) => self.reject(place),
        }
    }

    fn note_bodies_in_reach(&mut self, field: FieldSlot, bodies: Vec<FunctionId>) {
        let bodies = bodies.into_iter();
        self.lent
            .extend(bodies.map(|callee| LentObjects { field, callee }));
    }

    /// Walk what `expr` holds, stepping over what a call is lent —
    /// [`Self::lend_by`]. Every other operand is walked as it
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
        let positions = 0..call.args.len();
        let lends: Vec<Option<Lend<'_>>> = positions
            .map(|position| self.lend_by(call, position, &expr.ty))
            .collect();
        // A lend names its callee, so the target holds no expression to walk.
        if lends.iter().all(Option::is_none) {
            return walk_hir_expr(self, expr);
        }
        for (position, lend) in lends.into_iter().enumerate() {
            match lend {
                None => self.visit_expr(&call.args[position]),
                Some(Lend::Array(place)) => self.note_lent_objects(place, &call.target),
                Some(Lend::Object { place, index }) => {
                    self.visit_expr(index);
                    self.note_lent_objects(place, &call.target);
                    self.note_later_arguments(place, &call.args[position + 1..]);
                }
            }
        }
    }
}
