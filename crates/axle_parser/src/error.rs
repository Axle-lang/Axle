use axle_ast::Span;
use axle_lexer::LexError;
use std::fmt;

/// Parse error with position information
#[derive(Debug, Clone)]
pub struct ParseError {
    pub message: String,
    pub span: Span,
    pub hint: Option<String>,
}

impl ParseError {
    pub fn new(message: impl Into<String>, span: Span) -> Self {
        Self {
            message: message.into(),
            span,
            hint: None,
        }
    }

    pub fn with_hint(message: impl Into<String>, span: Span, hint: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            span,
            hint: Some(hint.into()),
        }
    }
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "Parse error at {}..{}: {}",
            self.span.start, self.span.end, self.message
        )?;
        if let Some(hint) = &self.hint {
            write!(f, "\n  hint: {}", hint)?;
        }
        Ok(())
    }
}

impl std::error::Error for ParseError {}

/// Convert Vec<LexError> to ParseError with proper span from first error
/// This preserves the location information instead of using dummy spans
pub fn lex_errors_to_parse_error(errors: Vec<LexError>) -> ParseError {
    if errors.is_empty() {
        ParseError::new("Unknown lexer error", Span::dummy())
    } else {
        // Use the real span from the first lexer error
        let first_error = &errors[0];
        let message = if errors.len() == 1 {
            first_error.message.clone()
        } else {
            format!(
                "Lexer error: {} (and {} more errors)",
                first_error.message,
                errors.len() - 1
            )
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
        assert_eq!(error.span.start, 0);
        assert_eq!(error.span.end, 10);
        assert_eq!(error.hint, None);
    }

    #[test]
    fn test_parse_error_with_hint() {
        let error = ParseError::with_hint("test error", Span::new(0, 10), "try this");
        assert_eq!(error.message, "test error");
        assert_eq!(error.hint, Some("try this".to_string()));
    }
}
