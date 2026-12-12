//! The two doors into the engine: [`check`] for the pass that reports, and
//! [`read`] for every lowering that takes a value.
//!
//! Both lower the AST's annotations into the engine's [`Written`] form and
//! run the same resolution over the same [`Vocabulary`], so what a reader
//! takes is exactly what the checker let through — a reader never decodes an
//! annotation itself, and never meets one the checker refused. The vocabulary
//! is an argument, not the receiver: the annotations are what is checked or
//! read, the vocabulary the context they are held to.

use axle_diagnostics::Span;

use axle_ast::declaration::{Annotation, AnnotationArg};
use axle_ast::expression::{Expression, ExpressionKind};
use axle_hir::program::AnnotationValue;

use axle_sema_kernel::annotation::{self, Literal, Resolved, Written, WrittenArg};

use super::report::refusal_error;
use super::site::Site;
use super::vocabulary::Vocabulary;
use crate::SemanticError;

/// Every refusal the annotations written on `site` earn under `vocabulary`,
/// as diagnostics.
pub(crate) fn check(
    annotations: &[Annotation],
    site: Site,
    vocabulary: Vocabulary,
) -> Vec<SemanticError> {
    let written = lower(annotations);
    annotation::resolve(vocabulary.registry(), &written, site)
        .refusals
        .into_iter()
        .map(|refusal| refusal_error(refusal, vocabulary))
        .collect()
}

/// What the annotations written on `site` state under `vocabulary`. A refused
/// annotation states nothing; the checker has reported it.
pub(crate) fn read(annotations: &[Annotation], site: Site, vocabulary: Vocabulary) -> Resolved<'_> {
    let written = lower(annotations);
    annotation::resolve(vocabulary.registry(), &written, site).resolved
}

/// The value the axis `name` states on a site, decoded into its HIR type.
pub(crate) fn axis<T: AnnotationValue>(resolved: &Resolved<'_>, name: &str) -> Option<T> {
    resolved.word(name).and_then(T::from_word)
}

fn lower(annotations: &[Annotation]) -> Vec<Written<'_, Span>> {
    annotations
        .iter()
        .map(|a| Written {
            name: &a.name,
            args: a.args.iter().map(lower_arg).collect(),
            at: a.span,
        })
        .collect()
}

fn lower_arg(arg: &AnnotationArg) -> WrittenArg<'_> {
    match arg {
        AnnotationArg::Positional(value) => WrittenArg {
            name: None,
            value: literal(value),
        },
        AnnotationArg::Named { name, value } => WrittenArg {
            name: Some(name),
            value: literal(value),
        },
    }
}

/// A bare identifier or a string's contents; every other expression is one
/// no value shape takes.
fn literal(value: &Expression) -> Literal<'_> {
    match &value.kind {
        ExpressionKind::Identifier(word) => Literal::Word(word),
        ExpressionKind::StringLiteral(text) => Literal::Text(text),
        _ => Literal::Other,
    }
}
