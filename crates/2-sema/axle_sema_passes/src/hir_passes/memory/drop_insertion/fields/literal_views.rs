//! The views a struct literal carries ([`super::disqualifier`]).
//!
//! A struct is a value: `Planes { data: self.data }` is a view of `self.data` under
//! another shape. Binding or returning the literal is therefore binding or returning
//! each of its parts, and a part is judged as if it stood alone.
//!
//! ```text
//!  return Planes { data: self.data }      return self.data
//!  let p = Pack { part: h.part, n: 1 }    let p = h.part
//! ```
//!
//! Entry: the value a `let` binds or a function returns. Exit: its parts, each marked
//! as judged. A literal in any other position keeps what it carries: the field is set
//! aside, which costs a leak and never a release under a live name.

use std::ptr;

use axle_hir_core::ids::LocalId;

use axle_hir::expr::{HirExpr, HirExprKind};

use super::disqualifier::FieldDisqualifier;

impl FieldDisqualifier<'_> {
    /// `local` holds what each part of the literals `init` can be looks at.
    pub(super) fn bind_literal_parts(&mut self, local: LocalId, init: &HirExpr) {
        for part in self.parts_judged_alone(init) {
            self.mark_judged(part);
            self.bind(local, part);
        }
    }

    /// The function hands its caller what each part of the literals `result` can be
    /// looks at.
    pub(super) fn return_literal_parts(&mut self, result: &HirExpr) {
        for part in self.parts_judged_alone(result) {
            self.mark_judged(part);
            self.escape_through_return(part);
        }
    }

    /// Take the mark of the part `value`, `true` when it was judged with the literal's
    /// own position. The walk reaches a part once, so the mark is spent.
    pub(super) fn take_judged_part(&mut self, value: &HirExpr) -> bool {
        self.judged_parts.remove(&ptr::from_ref(value))
    }

    /// Whether the part `value` may be a view, or is a literal whose own parts may.
    fn is_judged_alone(&self, value: &HirExpr) -> bool {
        self.is_viewable(&value.ty) || matches!(value.peel_casts().kind, HirExprKind::StructInit(_))
    }

    fn mark_judged(&mut self, part: &HirExpr) {
        self.judged_parts.insert(ptr::from_ref(part));
    }

    /// The parts, to be judged on their own, of the struct literals `value` can be.
    fn parts_judged_alone<'e>(&self, value: &'e HirExpr) -> Vec<&'e HirExpr> {
        value
            .value_leaves_through_casts()
            .into_iter()
            .filter_map(|leaf| match &leaf.kind {
                HirExprKind::StructInit(literal) => Some(&literal.fields),
                _ => None,
            })
            .flatten()
            .map(|field| &field.value)
            .filter(|part| self.is_judged_alone(part))
            .collect()
    }
}
