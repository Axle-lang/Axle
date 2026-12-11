//! Which local a write into a place changes the value of.
//!
//! A place names a binding's own value only while every step down to the
//! binding stays inside an aggregate held by value; whether a step does is the
//! type table's answer, which is why the question is the program's.
//!
//! Entry: the type table is filled. Exit: a pure answer.

use axle_hir_core::ids::LocalId;

use crate::expr::{HirExpr, PlaceStep, RootBinding};
use crate::program::HirProgram;

impl HirProgram {
    /// The local whose own value a write into `place` changes: every step from
    /// `place` down to that local stays inside a value (a struct, a tuple, a
    /// `T[N]`). A step through an object, a `T[]` or a pointer crosses a
    /// handle, and what lies beyond it is not the binding's value. A write
    /// rooted at a parameter, `self` or a global answers `None`.
    ///
    /// The address read and the cast coercion wraps around a written receiver
    /// are looked through first.
    pub fn local_holding_the_value(&self, place: &HirExpr) -> Option<LocalId> {
        let mut at = place.written_under_coercion();
        loop {
            if !self.is_aggregate_value(&at.ty) {
                return None;
            }
            at = match at.place_step() {
                None => return RootBinding::named_by(at)?.local(),
                Some(PlaceStep::Field(field)) => field.receiver.as_ref(),
                Some(PlaceStep::Index(access)) => access.receiver.as_ref(),
                Some(PlaceStep::TupleElement(base)) => base,
                Some(PlaceStep::SafeField(_) | PlaceStep::Deref(_) | PlaceStep::AddrOf(_)) => {
                    return None
                }
            };
        }
    }
}
