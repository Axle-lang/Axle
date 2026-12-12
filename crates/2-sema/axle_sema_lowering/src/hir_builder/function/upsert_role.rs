//! `@upsert("…")` → [`axle_hir_core::verdict::UpsertRole`].
//!
//! A keyed container declares which of its methods probes, which reads a slot,
//! which writes one. `hir_passes::idioms::upsert_idiom` then fuses a lookup-then-update
//! pair into a single probe using nothing but those declarations — it never
//! learns a method's name, so any container that makes the claims earns the
//! optimisation and renaming a method costs nothing.
//!
//! The role is a **claim about behaviour** (see [`axle_hir_core::verdict::UpsertRole`] for
//! what each one asserts), which is why it is written by the method's author
//! rather than inferred here: nothing in the signature distinguishes a probe
//! that mutates from one that does not.

use axle_hir_core::verdict::UpsertRole;

use axle_ast::declaration::{Annotation, AnnotationArg};
use axle_ast::expression::ExpressionKind;

use crate::error::SemanticError;
use crate::hir_builder::annotation::UPSERT;
use crate::hir_builder::ctx::LowerCtx;

/// Resolve `@upsert("…")` to a role. Absent → `None`, which is what leaves a
/// container untouched.
///
/// A malformed or unknown argument is **reported**, not ignored: the author
/// asked for a fusion, and silently declining would leave them looking at
/// unchanged output with nothing to read. A second `@upsert` is refused by
/// `pre_passes::annotation_check`, so the first is the one there is.
pub(super) fn resolve_upsert_role(
    ctx: &mut LowerCtx,
    annotations: &[Annotation],
) -> Option<UpsertRole> {
    let a = annotations.iter().find(|a| a.name == UPSERT)?;
    let role = word_of(a).and_then(UpsertRole::from_word);
    if role.is_none() {
        ctx.err(SemanticError::malformed_upsert_role(a.span));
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
