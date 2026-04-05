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

/// Convert Vec<LexError> to Vec<ParseError>, preserving all error locations
pub fn lex_errors_to_parse_errors(errors: Vec<LexError>) -> Vec<ParseError> {
    if errors.is_empty() {
        vec![ParseError::new("Unknown lexer error", Span::dummy())]
    } else {
        errors
            .into_iter()
            .map(|e| ParseError::new(e.message, e.span))
            .collect()
    }
}

/// Convert Vec<LexError> to a single ParseError, aggregating all errors in the message
pub fn lex_errors_to_parse_error(errors: Vec<LexError>) -> ParseError {
    if errors.is_empty() {
        ParseError::new("Unknown lexer error", Span::dummy())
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
