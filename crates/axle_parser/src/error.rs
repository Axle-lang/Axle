use axle_ast::Span as AstSpan;
use std::fmt;

/// Parse error with position information
#[derive(Debug, Clone)]
pub struct ParseError {
    pub message: String,
    pub span: AstSpan,
    pub hint: Option<String>,
}

impl ParseError {
    pub fn new(message: impl Into<String>, span: AstSpan) -> Self {
        Self {
            message: message.into(),
            span,
            hint: None,
        }
    }

    pub fn with_hint(message: impl Into<String>, span: AstSpan, hint: impl Into<String>) -> Self {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_error_creation() {
        let error = ParseError::new("test error", AstSpan::new(0, 10));
        assert_eq!(error.message, "test error");
        assert_eq!(error.span.start, 0);
        assert_eq!(error.span.end, 10);
        assert_eq!(error.hint, None);
    }

    #[test]
    fn test_parse_error_with_hint() {
        let error = ParseError::with_hint("test error", AstSpan::new(0, 10), "try this");
        assert_eq!(error.message, "test error");
        assert_eq!(error.hint, Some("try this".to_string()));
    }
}
