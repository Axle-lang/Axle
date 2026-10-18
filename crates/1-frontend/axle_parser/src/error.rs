use std::fmt;

use axle_ast::Span;

use axle_lexer::LexError;

/// Parse error with position information
#[derive(Debug, Clone)]
pub struct ParseError {
    pub message: String,
    pub span: Span,
    pub hint: Option<String>,
    /// Additional labeled spans rendered alongside `span`. Empty for
    /// single-span diagnostics.
    pub labels: Vec<(Span, String)>,
}

impl ParseError {
    pub fn new(message: impl Into<String>, span: Span) -> Self {
        Self {
            message: message.into(),
            span,
            hint: None,
            labels: Vec::new(),
        }
    }

    pub fn with_hint(message: impl Into<String>, span: Span, hint: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            span,
            hint: Some(hint.into()),
            labels: Vec::new(),
        }
    }

    /// Attach a secondary labeled span (e.g. "opening `{` here" on a
    /// missing-`}` diagnostic).
    pub fn with_label(mut self, span: Span, label: impl Into<String>) -> Self {
        self.labels.push((span, label.into()));
        self
    }

    /// Whether this error **names a fault** rather than reporting that a
    /// branch did not fit.
    ///
    /// A hint is exactly that claim: the message says what the author wrote
    /// wrongly and the hint says what to write instead. The distinction is
    /// what a speculative parse needs — a branch that did not fit is one to
    /// try another way, while a refusal that names the fault has no other
    /// branch to try, and replacing it with the next branch's "expected `)`"
    /// points the author at a token they never wrote.
    pub fn is_signposted(&self) -> bool {
        self.hint.is_some()
    }
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "Parse error at {}..{}: {}",
            self.span.start(),
            self.span.end(),
            self.message
        )?;
        if let Some(hint) = &self.hint {
            write!(f, "\n  hint: {}", hint)?;
        }
        Ok(())
    }
}

impl std::error::Error for ParseError {}

/// Convert `Vec<LexError>` to a single `ParseError`, aggregating all
/// errors in the message. The only caller is `strings.rs` when
/// interpolated sub-expressions fail to lex; `fallback` is the span of
/// the interpolation zone, used when the lexer reports no positioned
/// error so the diagnostic still points at real source bytes.
pub fn lex_errors_to_parse_error(errors: Vec<LexError>, fallback: Span) -> ParseError {
    if errors.is_empty() {
        ParseError::new("Unknown lexer error", fallback)
    } else {
        let first_error = &errors[0];
        let message = if errors.len() == 1 {
            first_error.message.clone()
        } else {
            let mut msg = format!("Lexer errors:\n  {}", first_error.message);
            for error in &errors[1..] {
                msg.push_str(&format!("\n  {}", error.message));
            }
            msg
        };
        ParseError::new(message, first_error.span)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_error_creation() {
        let error = ParseError::new("test error", Span::new(0, 10));
        assert_eq!(error.message, "test error");
        assert_eq!(error.span.start(), 0);
        assert_eq!(error.span.end(), 10);
        assert_eq!(error.hint, None);
    }

    #[test]
    fn test_parse_error_with_hint() {
        let error = ParseError::with_hint("test error", Span::new(0, 10), "try this");
        assert_eq!(error.message, "test error");
        assert_eq!(error.hint, Some("try this".to_string()));
    }

    #[test]
    fn test_parse_error_with_label_appends_secondary_span() {
        let error = ParseError::new("missing `}`", Span::new(20, 21))
            .with_label(Span::new(0, 1), "opening `{` here");
        assert_eq!(error.labels.len(), 1);
        assert_eq!(error.labels[0].0, Span::new(0, 1));
        assert_eq!(error.labels[0].1, "opening `{` here");
        // The primary span is untouched by attaching a label.
        assert_eq!(error.span, Span::new(20, 21));
    }

    #[test]
    fn test_lex_errors_to_parse_error_single_error_keeps_its_own_span() {
        let errors = vec![LexError::new("bad char".to_string(), Span::new(5, 6))];
        let err = lex_errors_to_parse_error(errors, Span::new(0, 0));
        assert_eq!(err.message, "bad char");
        assert_eq!(err.span, Span::new(5, 6));
    }

    #[test]
    fn test_lex_errors_to_parse_error_multiple_errors_aggregates_messages() {
        let errors = vec![
            LexError::new("first".to_string(), Span::new(1, 2)),
            LexError::new("second".to_string(), Span::new(3, 4)),
        ];
        let err = lex_errors_to_parse_error(errors, Span::new(0, 0));
        assert!(err.message.contains("first"));
        assert!(err.message.contains("second"));
        // The aggregate is reported at the FIRST error's span.
        assert_eq!(err.span, Span::new(1, 2));
    }

    #[test]
    fn test_lex_errors_to_parse_error_empty_uses_fallback_span() {
        // No positioned lexer error at all (a defensive case the caller
        // must still be able to render): the fallback span carries a real
        // source position instead of `Span::dummy()`.
        let err = lex_errors_to_parse_error(Vec::new(), Span::new(7, 9));
        assert_eq!(err.span, Span::new(7, 9));
        assert!(!err.message.is_empty());
    }
}
