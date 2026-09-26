//! E0011 — an `@name` outside the vocabulary `hir_builder::annotation` recognises.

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
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_unknown_declaration_annotation_names_the_typo_in_the_message() {
        let e = SemanticError::unknown_declaration_annotation(
            "fastmath",
            Some("fast"),
            "@fast, @strict",
            axle_ast::Span::dummy(),
        );
        assert_eq!(e.code, ErrorCode::E0011);
        assert!(e.message.contains("fastmath"));
        // The hint must come from the suggestion, not the vocabulary list.
        assert!(e
            .hint
            .as_deref()
            .is_some_and(|h| h.starts_with("did you mean `@fast`")));
    }

    #[test]
    fn test_unknown_declaration_annotation_without_a_suggestion_still_lists_the_vocabulary() {
        let e = SemanticError::unknown_declaration_annotation(
            "completely_unrelated",
            None,
            "@fast, @strict",
            axle_ast::Span::dummy(),
        );
        assert!(e
            .hint
            .as_deref()
            .is_some_and(|h| !h.starts_with("did you mean") && h.contains("@fast, @strict")));
    }
}
