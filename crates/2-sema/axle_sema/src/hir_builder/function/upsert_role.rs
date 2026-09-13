//! `@upsert("…")` → [`axle_hir::UpsertRole`].
//!
//! A keyed container declares which of its methods probes, which reads a slot,
//! which writes one. `hir_passes::upsert_idiom` then fuses a lookup-then-update
//! pair into a single probe using nothing but those declarations — it never
//! learns a method's name, so any container that makes the claims earns the
//! optimisation and renaming a method costs nothing.
//!
//! The role is a **claim about behaviour** (see [`axle_hir::UpsertRole`] for
//! what each one asserts), which is why it is written by the method's author
//! rather than inferred here: nothing in the signature distinguishes a probe
//! that mutates from one that does not.

use axle_ast::declaration::{Annotation, AnnotationArg};
use axle_ast::ExpressionKind;
use axle_hir::UpsertRole;

use super::super::ctx::LowerCtx;
use crate::error::SemanticError;

/// The annotation's name — the surface spelling of the whole mechanism, in one
/// place so nothing else spells it.
const UPSERT: &str = "upsert";

/// Resolve `@upsert("…")` to a role. Absent → `None`, which is what leaves a
/// container untouched.
///
/// A malformed or unknown argument is **reported**, not ignored: the author
/// asked for a fusion, and silently declining would leave them looking at
/// unchanged output with nothing to read. Only the last `@upsert` is kept when
/// several are written — the diagnostic is what carries the objection.
pub(super) fn resolve_upsert_role(
    ctx: &mut LowerCtx,
    annotations: &[Annotation],
) -> Option<UpsertRole> {
    let mut role = None;
    for a in annotations.iter().filter(|a| a.name == UPSERT) {
        match word_of(a).and_then(UpsertRole::from_word) {
            Some(r) => role = Some(r),
            None => ctx.err(SemanticError::malformed_upsert_role(a.span)),
        }
    }
    role
}

/// The single string argument an `@upsert` carries, if that is its shape.
fn word_of(a: &Annotation) -> Option<&str> {
    let [AnnotationArg::Positional(e)] = &a.args[..] else {
        return None;
    };
    match &e.kind {
        ExpressionKind::StringLiteral(s) => Some(s.as_str()),
        _ => None,
    }
}
