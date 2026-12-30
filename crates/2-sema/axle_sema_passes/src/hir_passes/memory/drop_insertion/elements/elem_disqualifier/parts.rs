//! Which candidate a value comes out of: the first question of the appearance walk
//! ([`super`]).
//!
//! ```text
//!  arr[i]                                the object in a slot   ┐
//!  arr[i].item, arr[i][j]                something inside it    │ a part of `arr`
//!  pick(arr[i])                          a call may hand it back│
//!  k   let k = arr[i];                   a name for one of them │
//!  n   match arr[i].slot { Full(n) … }                          ┘
//! ```
//!
//! The slot's object still owns what is read out of it, and the teardown releases
//! both: a part may be looked at, never given to another owner.
//!
//! Entry: any expression of the body. Exit: the arrays it may be a part of. Nothing
//! here disqualifies: [`super::looks`] says what a position does with a part.

use std::ptr;

use axle_hir_core::ids::LocalId;

use axle_hir::expr::{HirCallExpr, HirExpr, HirExprKind};

use super::Disqualifier;

impl Disqualifier<'_> {
    /// `true` when `value` names an object a candidate owns, or something inside one.
    pub(super) fn is_a_part(&self, value: &HirExpr) -> bool {
        !self.arrays_behind(value).is_empty()
    }

    /// The candidates `value` may be a part of.
    ///
    /// Empty for a value that names no object: a number, or a text or a counted
    /// handle, whose owners are settled elsewhere.
    pub(super) fn arrays_behind(&self, value: &HirExpr) -> Vec<LocalId> {
        let value = value.peel_transparent();
        if let Some((array, _)) = self.element_read(value) {
            return vec![array];
        }
        if let Some(arrays) = self.arrays_of_part_name(value) {
            return arrays.to_vec();
        }
        if !self.callees.facts.names_an_object(&value.ty) {
            return Vec::new();
        }
        if let HirExprKind::Call(call) = &value.kind {
            return self.arrays_handed_back_by(call, value);
        }
        match value.place_step() {
            Some(step) => self.arrays_behind(step.inner()),
            None => Vec::new(),
        }
    }

    /// The candidates `result`, what `call` answers, may be a part of. An array the
    /// call takes over is no longer this body's, so nothing it hands back is a part.
    fn arrays_handed_back_by(&self, call: &HirCallExpr, result: &HirExpr) -> Vec<LocalId> {
        let facts = self.callees.facts;
        facts
            .arguments_named_by_result(call, &result.ty)
            .into_iter()
            .filter(|named| !self.is_taken_over(call, named))
            .flat_map(|named| match self.bare_candidate(named) {
                Some(array) => vec![array],
                None => self.arrays_behind(named),
            })
            .collect()
    }

    /// `true` when `named` is a candidate `call` takes over whole.
    fn is_taken_over(&self, call: &HirCallExpr, named: &HirExpr) -> bool {
        let position = call.args.iter().position(|arg| ptr::eq(arg, named));
        position.is_some_and(|position| self.takes_over(call, position))
    }

    /// The candidates the local `value` reads holds a part of.
    pub(super) fn arrays_of_part_name(&self, value: &HirExpr) -> Option<&[LocalId]> {
        match value.kind {
            HirExprKind::Local(id) => self.part_names.get(&id).map(Vec::as_slice),
            _ => None,
        }
    }
}
