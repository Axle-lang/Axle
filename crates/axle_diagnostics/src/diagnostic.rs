//! Phase-agnostic diagnostic.
//!
//! ★ KEY INVARIANT: `message` is plain text. No `Debug`-formatted
//!   types ever leak into it. Diagnostic factories take pre-rendered
//!   strings (e.g. `pretty_type(&ty)` from `axle_sema::pretty`).
//!
//! Per-phase `XxxError` enums (currently `axle_sema::error::SemanticError`,
//! `axle_codegen::error::CodegenError`, `axle_parser::ParseError`) keep
//! flowing through the existing pipeline; the rearchitecture migration
//! will gradually convert their `to_diagnostic()` paths to emit
//! [`Diagnostic`] values directly.

use crate::code::ErrorCode;
use crate::span::Span;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    Error,
    Warning,
    Note,
}

/// A user-facing diagnostic.
#[derive(Debug, Clone)]
pub struct Diagnostic {
    pub code: ErrorCode,
    pub severity: Severity,
    pub message: String,
    pub span: Span,
    pub hint: Option<String>,
    /// Secondary spans pointing to related code (e.g. the
    /// declaration site that conflicts with this one).
    pub related: Vec<(Span, String)>,
}

impl Diagnostic {
    pub fn error(code: ErrorCode, message: impl Into<String>, span: Span) -> Self {
        Self {
            code,
            severity: Severity::Error,
            message: message.into(),
            span,
            hint: None,
            related: Vec::new(),
        }
    }

    pub fn warning(code: ErrorCode, message: impl Into<String>, span: Span) -> Self {
        Self {
            severity: Severity::Warning,
            ..Self::error(code, message, span)
        }
    }

    pub fn note(code: ErrorCode, message: impl Into<String>, span: Span) -> Self {
        Self {
            severity: Severity::Note,
            ..Self::error(code, message, span)
        }
    }

    pub fn with_hint(mut self, hint: impl Into<String>) -> Self {
        self.hint = Some(hint.into());
        self
    }

    pub fn with_related(mut self, span: Span, label: impl Into<String>) -> Self {
        self.related.push((span, label.into()));
        self
    }
}

/// Standard `Result` alias used by every phase.
pub type DiagResult<T> = Result<T, Vec<Diagnostic>>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn error_default_severity() {
        let d = Diagnostic::error(ErrorCode::E0101, "oops", Span::new(0, 1));
        assert_eq!(d.severity, Severity::Error);
        assert!(d.hint.is_none());
        assert!(d.related.is_empty());
    }

    #[test]
    fn warning_severity_overrides() {
        let d = Diagnostic::warning(ErrorCode::W0101, "unreachable", Span::new(0, 1));
        assert_eq!(d.severity, Severity::Warning);
    }

    #[test]
    fn with_hint_and_related_extend() {
        let d = Diagnostic::error(ErrorCode::E0101, "x", Span::new(0, 1))
            .with_hint("try y")
            .with_related(Span::new(5, 6), "see here");
        assert_eq!(d.hint.as_deref(), Some("try y"));
        assert_eq!(d.related.len(), 1);
    }
}
