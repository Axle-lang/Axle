//! `@axis(value)` → the HIR value it names (`@float(fast)` → `FpMode::Fast`,
//! `@heat(cold)` → `Heat::Cold`).
//!
//! An axis annotation answers one question with one word from a closed set,
//! [`AnnotationValue::WORDS`]. Anything else is **reported**, not ignored — a
//! missing or malformed value, a word the axis does not have, and a second
//! annotation on the same axis naming another value: the author asked for a
//! behaviour, and declining in silence would leave them reading unchanged
//! output with nothing to explain it. On a conflict the first value stands; the
//! diagnostic carries the objection.

use axle_ast::declaration::{Annotation, AnnotationArg};
use axle_ast::ExpressionKind;
use axle_common::edit_distance;
use axle_hir::AnnotationValue;

use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;

/// The value the `@axis(…)` annotations in `annotations` name, or `None` when
/// none is written.
pub(in crate::hir_builder) fn resolve<T: AnnotationValue + PartialEq>(
    ctx: &mut LowerCtx,
    annotations: &[Annotation],
    axis: &str,
) -> Option<T> {
    let mut chosen: Option<T> = None;
    for a in annotations.iter().filter(|a| a.name == axis) {
        let written = word_of(a);
        let Some(value) = written.and_then(T::from_word) else {
            let suggestion =
                written.and_then(|w| edit_distance::closest(w, T::WORDS.iter().copied()));
            ctx.err(SemanticError::malformed_axis_annotation(
                axis,
                written,
                suggestion,
                T::WORDS,
                a.span,
            ));
            continue;
        };
        match &chosen {
            Some(first) if *first != value => {
                ctx.err(SemanticError::conflicting_axis_annotation(axis, a.span));
            }
            Some(_) => {}
            None => chosen = Some(value),
        }
    }
    chosen
}

/// The one bare word an axis annotation carries, if that is its shape.
fn word_of(a: &Annotation) -> Option<&str> {
    let [AnnotationArg::Positional(e)] = &a.args[..] else {
        return None;
    };
    match &e.kind {
        ExpressionKind::Identifier(word) => Some(word.as_str()),
        _ => None,
    }
}
