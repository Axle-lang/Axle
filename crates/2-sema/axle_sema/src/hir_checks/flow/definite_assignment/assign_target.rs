//! What an assignment *target* defines.
//!
//! Pipeline role: the half of the definite-assignment walk that reads an
//! [`HirLValue`] rather than an expression. Entry: the target of an
//! assignment, a compound-assign or an inc-dec. Exit: the bare local it
//! names is marked assigned, and every sub-expression it reaches on the
//! way — a receiver, an index — is visited as the *read* it is.
//!
//! Split from the walk itself because the two answer different questions
//! about different node families, and the walk is long enough that the
//! lvalue rules were hard to find inside it.

use axle_hir::visitor::HirVisit;
use axle_hir::HirLValue;

use super::DefiniteAssignment;

impl<'a> DefiniteAssignment<'a> {
    /// Define the target of an assignment / compound-assign / inc-dec: a
    /// bare local is marked assigned; any other lvalue (`field`, `index`,
    /// `deref`) is a define-through-a-place whose receiver / index are
    /// *reads*, visited as expressions. "Assign target" and "define" are
    /// the same operation here — a compound or inc-dec conservatively
    /// counts as a definition of the bare local it names.
    pub(super) fn visit_assign_target(&mut self, target: &HirLValue) {
        match target {
            HirLValue::Local(id) => self.mark_assigned(*id),
            HirLValue::Param(_) | HirLValue::Error => {}
            HirLValue::Field { receiver, .. } => self.visit_expr(receiver),
            HirLValue::Index { receiver, idx, .. } => {
                self.visit_expr(receiver);
                self.visit_expr(idx);
            }
            HirLValue::Deref(inner) => self.visit_expr(inner),
        }
    }
}
