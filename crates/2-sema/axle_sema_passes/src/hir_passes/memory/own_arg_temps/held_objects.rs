//! The operands that are only a look at what a place holds (an object, an array, a text),
//! while a later operand of the same operation may free it.
//!
//! ```text
//! join(h.part, h.replace(8))          `replace` stores over `h.part` and frees Part 7,
//!                                     which `join` is still to read
//!
//! let t = h.part;
//! join(t, h.replace(8))               `t` looks at Part 7: the store leaves it alone
//! ```
//!
//! The name owns nothing. It is what `drop_insertion` looks for before it lets a store
//! release what a field held, and an operand that is already evaluated shows it nothing.
//!
//! A counted handle needs none of this, since its name takes a count
//! ([`super::held_handles`]).
//!
//! Entry: one operand of an operation. Exit: whether it is such a look, and the name.

use axle_hir_core::ty::HirType;

use axle_hir::expr::HirExpr;
use axle_hir::stmt::HirStmt;

use super::operand::{reads_a_stored_handle, Operand, ReleasedBy};
use super::{ArgsOwner, Binder};

impl Binder<'_> {
    /// Whether `operand` is lent or read by an operator, and names storage it does not own:
    /// read out of a place, or handed back by a call that may answer one of its own
    /// arguments.
    ///
    /// An argument the callee or the object being built takes over is left out.
    pub(super) fn is_a_look_at_stored_storage(&self, operand: &Operand<'_>) -> bool {
        let is_taken_over = match operand.handed_to {
            Some(ArgsOwner::Call | ArgsOwner::Method) | None => false,
            Some(ArgsOwner::Constructor) => true,
        };
        operand.released_by == ReleasedBy::Caller
            && !is_taken_over
            && self.names_uncounted_storage(&operand.expr.ty)
            && self.may_look_into_a_place(operand.expr)
    }

    /// Whether a value of type `ty` names an object, a buffer, a text or something that
    /// holds one, with no count of its own.
    fn names_uncounted_storage(&self, ty: &HirType) -> bool {
        !ty.is_strong_refcounted() && !self.known.facts.names_no_storage(ty)
    }

    /// Whether `value` may be, on one path at least, something a place holds. The payload
    /// view of a counted handle lives as long as that handle.
    fn may_look_into_a_place(&self, value: &HirExpr) -> bool {
        let mut values = value.value_leaves_through_casts().into_iter();
        values.any(|leaf| {
            let is_borrowed =
                leaf.place_step().is_some() || self.known.facts.result_names_an_argument(leaf);
            is_borrowed && !leaf.ty.is_strong_refcounted()
        })
    }

    /// Name `look`, and the counted handle it is read through.
    pub(super) fn name_the_object(&mut self, look: &mut HirExpr) -> Vec<HirStmt> {
        let mut decls = match reads_a_stored_handle(look) {
            true => self.name_the_handle(look),
            false => Vec::new(),
        };
        decls.extend(self.name_owed(look));
        decls
    }

    /// [`Self::name_the_object`] for an operand that cannot move. A struct has no null for
    /// its name to wait at, and stays as it is.
    pub(super) fn name_the_object_behind_a_pin(&mut self, look: &mut HirExpr) -> Vec<HirStmt> {
        let mut decls = match reads_a_stored_handle(look) {
            true => self.name_the_handle_behind_a_pin(look),
            false => Vec::new(),
        };
        match Self::can_start_at_null(&look.ty) {
            true => decls.push(self.fill_in_place(look)),
            false => self.name_inside(look),
        }
        decls
    }
}

#[cfg(test)]
#[path = "held_objects_tests.rs"]
mod tests;
