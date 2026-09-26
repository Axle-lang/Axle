//! Declaration annotations: E0011 — an `@name` outside the vocabulary
//! `hir_builder::annotation` recognises, an axis value outside its closed set,
//! a `@link` field it does not have — and E0001 for two values on one axis or
//! a `@link` that does not say plainly what it binds.

use crate::error::{ErrorCode, SemanticError};

impl SemanticError {
    /// E0011 — an `@name` on a declaration, method or field names nothing this
    /// compiler gives meaning to.
    pub fn unknown_declaration_annotation(
        name: &str,
        suggestion: Option<&str>,
        valid: &str,
        span: axle_ast::Span,
    ) -> Self {
        let message = format!("`@{name}` is not a recognised annotation");
        let hint = match suggestion {
            Some(closest) => {
                format!("did you mean `@{closest}`? The recognised annotations are {valid}.")
            }
            None => format!("The recognised annotations are {valid}."),
        };
        Self::with_hint(ErrorCode::E0011, message, span, hint)
    }

    /// E0011 — an axis annotation (`@float(…)`, `@heat(…)`) whose value is
    /// missing, is not one bare word, or is a word the axis does not have.
    /// `written` is the word when there was one; `words` are the axis's.
    pub fn malformed_axis_annotation(
        axis: &str,
        written: Option<&str>,
        suggestion: Option<&str>,
        words: &[&str],
        span: axle_ast::Span,
    ) -> Self {
        let message = match written {
            Some(word) => format!("`{word}` is not a value of `@{axis}`"),
            None => format!("`@{axis}` takes one value, written as a bare word"),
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
        Self::with_hint(ErrorCode::E0011, message, span, hint)
    }

    /// E0011 — a `@link(field = …)` names a field `@link` does not have.
    pub fn unknown_link_field(
        field: &str,
        suggestion: Option<&str>,
        fields: &[&str],
        span: axle_ast::Span,
    ) -> Self {
        let message = format!("`{field}` is not a field of `@link`");
        let known = fields
            .iter()
            .map(|f| format!("`{f}`"))
            .collect::<Vec<_>>()
            .join(", ");
        let hint = match suggestion {
            Some(closest) => format!("did you mean `{closest}`? `@link` takes {known}."),
            None => format!("`@link` takes {known}."),
        };
        Self::with_hint(ErrorCode::E0011, message, span, hint)
    }

    /// E0001 — a `@link` that names nothing, writes a value positionally or a
    /// field twice, or gives `symbol` something other than a non-empty string.
    /// Falling back to the standard mangling would leave an undefined symbol
    /// at link time, or bind the wrong one.
    pub fn malformed_link(span: axle_ast::Span) -> Self {
        Self::with_hint(
            ErrorCode::E0001,
            "malformed `@link` annotation",
            span,
            "Name each field once, with a non-empty string: `@link(symbol = \"c_symbol\")`.",
        )
    }

    /// E0001 — a second annotation on one axis names another value: two
    /// answers to one question, of which the compiler will not pick one.
    pub fn conflicting_axis_annotation(axis: &str, span: axle_ast::Span) -> Self {
        Self::with_hint(
            ErrorCode::E0001,
            format!("conflicting `@{axis}` annotations"),
            span,
            format!("Keep one `@{axis}(…)`: the axis takes a single value."),
        )
    }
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
            axle_ast::Span::dummy(),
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
            axle_ast::Span::dummy(),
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
            Some("fsat"),
            Some("fast"),
            &["fast", "strict"],
            axle_ast::Span::dummy(),
        );
        assert_eq!(e.code, ErrorCode::E0011);
        assert!(e.message.contains("`fsat`"));
        assert!(e.hint.as_deref().is_some_and(
            |h| h.starts_with("did you mean `@float(fast)`") && h.contains("`@float(strict)`")
        ));
    }

    #[test]
    fn test_malformed_axis_annotation_without_a_value_says_one_is_needed() {
        let e = SemanticError::malformed_axis_annotation(
            "heat",
            None,
            None,
            &["cold"],
            axle_ast::Span::dummy(),
        );
        assert!(e.message.contains("takes one value"));
        assert!(e
            .hint
            .as_deref()
            .is_some_and(|h| h.contains("`@heat(cold)`")));
    }
}
