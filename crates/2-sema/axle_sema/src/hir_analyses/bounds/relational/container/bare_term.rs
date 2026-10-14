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
pub(super) fn bare_term(e: &HirExpr) -> Option<Term> {
    match &e.kind {
        HirExprKind::Local(id) => Some(Term::Local(id.0)),
        HirExprKind::Param(id) => Some(Term::Param(id.0)),
        _ => None,
    }
}
