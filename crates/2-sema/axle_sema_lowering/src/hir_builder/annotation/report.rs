//! Each engine refusal, worded as the diagnostic the user reads.
//!
//! The engine says *what* failed and carries the data; the wording, the code
//! and the hint are Axle's, and live in the `error::msg` factories this only
//! routes to. A name out of the vocabulary, an axis without one of its words
//! and a field it lacks are E0011, an annotation off its sites E0012, and a
//! malformed or contradictory one E0001.

use std::collections::HashSet;

use axle_diagnostics::Span;

use axle_sema_kernel::annotation::{Refusal, Suggestion};

use super::site::Site;
use super::vocabulary::Vocabulary;
use crate::SemanticError;

/// Keep the first of each diagnostic that says the same thing at the same span.
///
/// Each member of an `extern … from` block carries the block's annotations, so
/// a mistake written once on the block is met once per member. Two different
/// refusals of one annotation differ in their message and both stay.
pub(crate) fn dedup_repeated(errors: &mut Vec<SemanticError>) {
    let mut seen: HashSet<(Span, String)> = HashSet::new();
    // The key owns its message because `retain` borrows the list it is
    // filtering, so a borrowed key could not outlive the closure call.
    errors.retain(|error| seen.insert((error.span, error.message.clone())));
}

/// The diagnostic `refusal` earns.
pub(super) fn refusal_error(
    refusal: Refusal<'_, Span, Site>,
    vocabulary: Vocabulary,
) -> SemanticError {
    match refusal {
        Refusal::Unknown {
            name,
            suggestion,
            at,
        } => SemanticError::unknown_declaration_annotation(
            name,
            suggestion.map(written_form).as_deref(),
            &vocabulary.known_list(),
            at,
        ),
        Refusal::Misplaced {
            name,
            site,
            sites,
            at,
        } => SemanticError::misplaced_annotation(name, site.describe(), &site_list(sites), at),
        Refusal::UnexpectedArguments { name, at } => {
            SemanticError::annotation_takes_no_arguments(name, at)
        }
        Refusal::MissingWord { name, words, at } => {
            SemanticError::malformed_axis_annotation(name, None, None, words, at)
        }
        Refusal::UnknownWord {
            name,
            written,
            suggestion,
            words,
            at,
        } => SemanticError::malformed_axis_annotation(name, Some(written), suggestion, words, at),
        Refusal::ConflictingWords { name, at } => {
            SemanticError::conflicting_axis_annotation(name, at)
        }
        Refusal::Repeated { name, at } => SemanticError::repeated_annotation(name, at),
        Refusal::UnknownField {
            name,
            field,
            suggestion,
            fields,
            at,
        } => SemanticError::unknown_annotation_field(name, field, suggestion, fields, at),
        Refusal::NoFields { name, fields, at } => {
            SemanticError::annotation_names_no_field(name, fields, at)
        }
        Refusal::PositionalField { name, fields, at } => {
            SemanticError::positional_annotation_field(name, fields, at)
        }
        Refusal::RepeatedField {
            name,
            field,
            fields,
            at,
        } => SemanticError::repeated_annotation_field(name, field, fields, at),
        Refusal::BadFieldValue {
            name,
            field,
            fields,
            at,
        } => SemanticError::empty_annotation_field(name, field, fields, at),
    }
}

/// A suggestion as it would be written, without its `@`.
fn written_form(suggestion: Suggestion) -> String {
    match suggestion {
        Suggestion::Name(name) => name.to_string(),
        Suggestion::Value { name, word } => format!("{name}({word})"),
    }
}

/// `a function, a method`: the sites a diagnostic offers instead.
fn site_list(sites: &[Site]) -> String {
    sites
        .iter()
        .map(|site| site.describe())
        .collect::<Vec<_>>()
        .join(", ")
}
