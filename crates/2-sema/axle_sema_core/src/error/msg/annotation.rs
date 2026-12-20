//! Declaration annotations, as the annotation engine refuses them
//! (`hir_builder::annotation::report` routes each refusal here):
//!
//! - E0011 — a name outside the vocabulary, an axis written without one of its
//!   words or with a word outside them, a field the annotation does not have;
//! - E0012 — a known annotation on a site it does not concern;
//! - E0001 — a malformed or contradictory one: two values on one axis, a
//!   second annotation written once per site, fields that do not say plainly
//!   what they state, a marker with arguments, and `@inline(always)` beside
//!   `@heat(cold)`, which the function builder raises because the two live on
//!   different axes.

use axle_diagnostics::Span;

use crate::error::{ErrorCode, SemanticError};

impl SemanticError {
    /// E0011 — an `@<name>` on a declaration, method or field names nothing this
    /// compiler gives meaning to.
    pub fn unknown_declaration_annotation(
        name: &str,
        suggestion: Option<&str>,
        valid: &str,
        span: Span,
    ) -> Self {
        let message = format!("`@{name}` is not a recognised annotation");
        let hint = match suggestion {
            Some(closest) => {
                format!("did you mean `@{closest}`? The recognised annotations are {valid}.")
            }
            None => format!("The recognised annotations are {valid}."),
        };
        Self::new(ErrorCode::E0011, message, span)
            .with_primary_label("not a known annotation")
            .with_hint(hint)
    }

    /// E0011 — an axis annotation (`@float(…)`, `@heat(…)`) whose value is
    /// missing, is not one bare word, or is a word the axis does not have.
    /// `written` is the word when there was one; `words` are the axis's.
    pub fn malformed_axis_annotation(
        axis: &str,
        written: Option<&str>,
        suggestion: Option<&str>,
        words: &[&str],
        span: Span,
    ) -> Self {
        let (message, label) = match written {
            Some(word) => (
                format!("`{word}` is not a value of `@{axis}`"),
                "value not accepted by this annotation",
            ),
            None => (
                format!("`@{axis}` takes one value, written as a bare word"),
                "no value written",
            ),
        };
        let forms = words
            .iter()
            .map(|w| format!("`@{axis}({w})`"))
            .collect::<Vec<_>>()
            .join(", ");
        let hint = match suggestion {
            Some(closest) => format!("did you mean `@{axis}({closest})`? It takes one of {forms}."),
            None => format!("It takes one of {forms}."),
        };
        Self::new(ErrorCode::E0011, message, span)
            .with_primary_label(label)
            .with_hint(hint)
    }

    /// E0011 — a field annotation (`@link(field = …)`) names a field it does
    /// not have.
    pub fn unknown_annotation_field(
        annotation: &str,
        field: &str,
        suggestion: Option<&str>,
        fields: &[&str],
        span: Span,
    ) -> Self {
        let message = format!("`{field}` is not a field of `@{annotation}`");
        let known = field_list(fields);
        let hint = match suggestion {
            Some(closest) => format!("did you mean `{closest}`? `@{annotation}` takes {known}."),
            None => format!("`@{annotation}` takes {known}."),
        };
        Self::new(ErrorCode::E0011, message, span)
            .with_primary_label("field not accepted by this annotation")
            .with_hint(hint)
    }

    /// E0001 — a field annotation that names no field. The field annotations
    /// below share one hint; for `@link`, reading past any of these faults
    /// would fall back to the standard mangling and leave an undefined symbol
    /// at link time, or bind the wrong one.
    pub fn annotation_names_no_field(annotation: &str, fields: &[&str], span: Span) -> Self {
        fields_error(
            format!("`@{annotation}` names no field"),
            "no field name written",
            annotation,
            fields,
            span,
        )
    }

    /// E0001 — a field annotation given a value without its field name.
    pub fn positional_annotation_field(annotation: &str, fields: &[&str], span: Span) -> Self {
        fields_error(
            format!("`@{annotation}` takes named fields, not a positional value"),
            "positional value written here",
            annotation,
            fields,
            span,
        )
    }

    /// E0001 — a field written twice on one site, in one annotation or two.
    pub fn repeated_annotation_field(
        annotation: &str,
        field: &str,
        fields: &[&str],
        span: Span,
    ) -> Self {
        fields_error(
            format!("`{field}` of `@{annotation}` is written twice"),
            "written a second time here",
            annotation,
            fields,
            span,
        )
    }

    /// E0001 — a field given something other than a non-empty string.
    pub fn empty_annotation_field(
        annotation: &str,
        field: &str,
        fields: &[&str],
        span: Span,
    ) -> Self {
        fields_error(
            format!("`{field}` of `@{annotation}` takes a non-empty string"),
            "value is empty or not a string",
            annotation,
            fields,
            span,
        )
    }

    /// E0001 — a second annotation of a name written at most once per site:
    /// its reader reads one, so the other would be silently dropped.
    pub fn repeated_annotation(annotation: &str, span: Span) -> Self {
        Self::new(
            ErrorCode::E0001,
            format!("`@{annotation}` is written twice here"),
            span,
        )
        .with_primary_label("second annotation on this site")
        .with_hint(format!(
            "Write one `@{annotation}(…)` stating everything it means to say."
        ))
    }

    /// E0012 — an annotation on a site it does not concern. Nothing reads it
    /// there, so it would compile as if it were absent.
    pub fn misplaced_annotation(annotation: &str, site: &str, sites: &str, span: Span) -> Self {
        Self::new(
            ErrorCode::E0012,
            format!("`@{annotation}` does not apply to {site}"),
            span,
        )
        .with_primary_label("annotation written on this declaration")
        .with_hint(format!(
            "`@{annotation}` applies to {sites}; move it there, or remove it."
        ))
    }

    /// E0001 — a marker annotation written with arguments.
    pub fn annotation_takes_no_arguments(annotation: &str, span: Span) -> Self {
        Self::new(
            ErrorCode::E0001,
            format!("`@{annotation}` takes no arguments"),
            span,
        )
        .with_primary_label("arguments written here")
        .with_hint(format!("Write it bare: `@{annotation}`."))
    }

    /// E0001 — `@inline(always)` on a function declared `@heat(cold)`: one copies
    /// the body into every caller, the other keeps it out of all of them.
    pub fn always_inline_declared_cold(span: Span) -> Self {
        Self::new(
            ErrorCode::E0001,
            "`@inline(always)` conflicts with `@heat(cold)` on the same function",
            span,
        )
        .with_primary_label("`@inline(always)` written here")
        .with_hint(
            "`@inline(always)` copies the body into every caller, and `@heat(cold)` keeps \
             it out of all of them: remove one of the two.",
        )
    }

    /// E0001 — a second annotation on one axis names another value: two
    /// answers to one question, of which the compiler will not pick one.
    pub fn conflicting_axis_annotation(axis: &str, span: Span) -> Self {
        Self::new(
            ErrorCode::E0001,
            format!("Conflicting `@{axis}` annotations on one declaration"),
            span,
        )
        .with_primary_label(format!("second `@{axis}` annotation here"))
        .with_hint(format!(
            "Keep one `@{axis}(…)`: the axis takes a single value."
        ))
    }
}

/// The shared shape of a field annotation's E0001: the fault, how the
/// annotation is written, and the note under the span.
fn fields_error(
    message: String,
    label: &str,
    annotation: &str,
    fields: &[&str],
    span: Span,
) -> SemanticError {
    let example = fields.first().copied().unwrap_or("field");
    SemanticError::new(ErrorCode::E0001, message, span)
        .with_primary_label(label)
        .with_hint(format!(
            "Name each field once, with a non-empty string: \
             `@{annotation}({example} = \"…\")`. It takes {}.",
            field_list(fields)
        ))
}

/// `` `a`, `b` ``: the fields a diagnostic offers.
fn field_list(fields: &[&str]) -> String {
    fields
        .iter()
        .map(|f| format!("`{f}`"))
        .collect::<Vec<_>>()
        .join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_unknown_declaration_annotation_names_the_typo_in_the_message() {
        let e = SemanticError::unknown_declaration_annotation(
            "floatt",
            Some("float"),
            "@float, @heat",
            Span::dummy(),
        );
        assert_eq!(e.code, ErrorCode::E0011);
        assert!(e.message.contains("floatt"));
        // The hint must come from the suggestion, not the vocabulary list.
        assert!(e
            .hint
            .as_deref()
            .is_some_and(|h| h.starts_with("did you mean `@float`")));
    }

    #[test]
    fn test_unknown_declaration_annotation_without_a_suggestion_still_lists_the_vocabulary() {
        let e = SemanticError::unknown_declaration_annotation(
            "completely_unrelated",
            None,
            "@float, @heat",
            Span::dummy(),
        );
        assert!(e
            .hint
            .as_deref()
            .is_some_and(|h| !h.starts_with("did you mean") && h.contains("@float, @heat")));
    }

    #[test]
    fn test_malformed_axis_annotation_suggests_the_closest_value_in_axis_form() {
        let e = SemanticError::malformed_axis_annotation(
            "float",
            Some("strcit"),
            Some("strict"),
            &["fast", "strict"],
            Span::dummy(),
        );
        assert_eq!(e.code, ErrorCode::E0011);
        assert!(e.message.contains("`strcit`"));
        assert!(e.hint.as_deref().is_some_and(
            |h| h.starts_with("did you mean `@float(strict)`") && h.contains("`@float(fast)`")
        ));
    }

    #[test]
    fn test_misplaced_annotation_names_the_site_and_where_it_applies() {
        let e = SemanticError::misplaced_annotation(
            "layout",
            "a function",
            "a class, a struct",
            Span::dummy(),
        );
        assert_eq!(e.code, ErrorCode::E0012);
        assert!(e.message.contains("does not apply to a function"));
        assert!(e
            .hint
            .as_deref()
            .is_some_and(|h| h.contains("applies to a class, a struct")));
    }

    #[test]
    fn test_repeated_annotation_field_names_the_field() {
        let e =
            SemanticError::repeated_annotation_field("link", "symbol", &["symbol"], Span::dummy());
        assert_eq!(e.code, ErrorCode::E0001);
        assert!(e.message.contains("`symbol` of `@link`"));
        assert!(e
            .hint
            .as_deref()
            .is_some_and(|h| h.contains("`@link(symbol = \"…\")`")));
    }

    #[test]
    fn test_malformed_axis_annotation_without_a_value_says_one_is_needed() {
        let e =
            SemanticError::malformed_axis_annotation("heat", None, None, &["cold"], Span::dummy());
        assert!(e.message.contains("takes one value"));
        assert!(e
            .hint
            .as_deref()
            .is_some_and(|h| h.contains("`@heat(cold)`")));
    }
}
