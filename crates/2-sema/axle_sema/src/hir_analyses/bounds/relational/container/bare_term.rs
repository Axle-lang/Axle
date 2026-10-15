//! The one mapping from a bare `Local` / `Param` read to a difference-domain
//! [`Term`], shared by the container tier's two guard recognisers
//! ([`super::grow_precondition`]'s `q > self.cap`, [`super::positivity_discharge`]'s
//! `q > self.field`).
//!
//! Only a bare read qualifies: a field, an array length or any compound operand
//! is not the `q` those guards bound, so it maps to `None` rather than a term.

use axle_hir::{HirExpr, HirExprKind};

use crate::hir_analyses::relational::domain::terms::Term;

/// A bare `Local` / `Param` read as a difference-domain term.
///
/// Named `binding_term`, not `bare_term`: a *different* `bare_term` (the
/// receiver-aware one in `domain::decompose::operands`) exists in this tree, and
/// two functions of one name answering different questions is a name that stops
/// speaking. This one is the container tier's — it maps a bare binding read to
/// the terminal `Local` / `Param` and nothing else.
pub(super) fn binding_term(e: &HirExpr) -> Option<Term> {
    match &e.kind {
        HirExprKind::Local(id) => Some(Term::Local(id.0)),
        HirExprKind::Param(id) => Some(Term::Param(id.0)),
        _ => None,
    }
}
