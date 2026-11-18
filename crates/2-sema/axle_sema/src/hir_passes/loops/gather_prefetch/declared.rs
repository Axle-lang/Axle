//! Whether a gather's receiver is a local the loop body itself binds.
//!
//! The gather hint sits at the **head** of a loop body and re-emits two array
//! receivers there, so a receiver the body binds does not exist yet at the
//! point the hint would name it: codegen has no slot for it, and a program that
//! compiles at `-O0` would stop compiling at `-O1`. The body's binders are
//! `HirBlock::bound_locals`, every binder form named once; split from
//! [`super::recognise`] because the shape of a gather and the provenance of
//! its receivers are different questions.

use std::collections::HashSet;

use axle_hir::{HirExpr, HirExprKind, LocalId};

/// Whether `receiver` names a local the loop body itself declares.
pub(super) fn declared_inside(receiver: &HirExpr, body_locals: &HashSet<LocalId>) -> bool {
    matches!(&receiver.kind, HirExprKind::Local(id) if body_locals.contains(id))
}
