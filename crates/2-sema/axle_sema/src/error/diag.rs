//! `SemanticError` — the diagnostic value passed up through
//! `Result<_, Vec<SemanticError>>`.
//!
//! The `def_error!` macro declared here is the canonical way to add
//! a new factory: it generates the constructor body and keeps the
//! message format string colocated with the function signature.
//! Bespoke factories (multi-line text, runtime-computed type names,
//! etc.) stay hand-written in their themed `msg/*.rs` module.

use std::fmt;

use serde::{Deserialize, Serialize};

use axle_ast::Span;

use super::code::ErrorCode;

/// Which name-resolution phrasing an [`SemanticErrorData::UndefinedName`]
/// carries, so a consumer (the LSP quick-fix) can target the right
/// candidate set — locals/params for a variable, top-level `fn`s for a
/// function — without re-parsing the rendered message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum NameKind {
    Variable,
    Function,
}

/// Machine-readable payload attached to a [`SemanticError`].
///
/// The rendered `message` stays the human-facing text; `data` carries
/// the same facts in a structured form so downstream tools (the LSP
/// `code_actions` provider) build quick fixes off typed fields instead
/// of pattern-matching the message string. Most errors carry
/// [`SemanticErrorData::None`]; only the variants with an actionable
/// fix populate it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum SemanticErrorData {
    #[default]
    None,
    /// An undefined identifier (E0002).
    UndefinedName { name: String, kind: NameKind },
    /// A stdlib type referenced without an explicit `use` (E0002).
    StdlibTypeNeedsUse { name: String, module_path: String },
}

/// Semantic error with optional hint and additional labeled spans.
#[derive(Debug, Clone)]
pub struct SemanticError {
    pub code: ErrorCode,
    pub message: String,
    /// Primary span — where the diagnostic "points at" for `--> file:line:col`
    /// reporting.
    pub span: Span,
    pub hint: Option<String>,
    /// Additional labeled spans rendered alongside `span`. Used to point at
    /// related source locations — e.g. "declared as i32 here" on the type
    /// annotation while the primary span underlines the offending expression.
    /// Empty for single-span diagnostics, which still render with the source
    /// snippet + underline of `span` alone.
    pub labels: Vec<(Span, String)>,
    /// Machine-readable payload for consumers that build a fix off the
    /// error (the LSP). Defaults to [`SemanticErrorData::None`]; the
    /// factories that have an actionable structured form set it via
    /// [`SemanticError::with_data`].
    pub data: SemanticErrorData,
}

/// Anchor for a diagnostic about the program as a whole — no missing `main`, an
/// invalid pass table — which has no source node to point at.
pub(crate) fn program_start_span() -> Span {
    Span::new(0, 0)
}

impl SemanticError {
    /// Build an error with code, message, and source location.
    pub fn new(code: ErrorCode, message: impl Into<String>, span: Span) -> Self {
        Self {
            code,
            message: message.into(),
            span,
            hint: None,
            labels: Vec::new(),
            data: SemanticErrorData::None,
        }
    }

    /// Build an error with an additional `help: …` hint shown after
    /// the main message.
    pub fn with_hint(
        code: ErrorCode,
        message: impl Into<String>,
        span: Span,
        hint: impl Into<String>,
    ) -> Self {
        Self {
            code,
            message: message.into(),
            span,
            hint: Some(hint.into()),
            labels: Vec::new(),
            data: SemanticErrorData::None,
        }
    }

    /// Attach a secondary labeled span (e.g. "declared as i32 here").
    /// Renders alongside the primary `span` underline.
    pub fn with_label(mut self, span: Span, label: impl Into<String>) -> Self {
        self.labels.push((span, label.into()));
        self
    }

    /// Attach a machine-readable [`SemanticErrorData`] payload, consumed
    /// by tooling that builds a fix off the typed fields rather than the
    /// rendered message.
    pub fn with_data(mut self, data: SemanticErrorData) -> Self {
        self.data = data;
        self
    }
}

impl fmt::Display for SemanticError {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "error[{}]: {}", self.code, self.message)?;
        if let Some(hint) = &self.hint {
            write!(f, "\nhelp: {}", hint)?;
        }
        Ok(())
    }
}

impl std::error::Error for SemanticError {}

/// Generate a `SemanticError::*` factory.
///
/// Two shapes:
///
/// ```ignore
/// def_error!(name(arg: ty, …) = E0001, "format {arg}");
/// def_error!(name(arg: ty, …) = E0001, "msg", hint = "hint");
/// ```
///
/// In both shapes the format string captures the function arguments
/// directly (Rust 2021 implicit format-arg capture); `span: Span`
/// is appended automatically as the trailing positional parameter.
macro_rules! def_error {
    ($name:ident($($arg:ident : $ty:ty),* $(,)?) = $code:ident, $fmt:literal $(,)?) => {
        pub fn $name($($arg: $ty,)* span: ::axle_ast::Span) -> Self {
            Self::new($crate::error::ErrorCode::$code, format!($fmt), span)
        }
    };
    (
        $name:ident($($arg:ident : $ty:ty),* $(,)?) = $code:ident,
        $fmt:literal,
        hint = $hint:literal $(,)?
    ) => {
        pub fn $name($($arg: $ty,)* span: ::axle_ast::Span) -> Self {
            Self::with_hint(
                $crate::error::ErrorCode::$code,
                format!($fmt),
                span,
                format!($hint),
            )
        }
    };
}

pub(crate) use def_error;

#[cfg(test)]
mod tests {
    use axle_ast::Span;

    use super::*;

    #[test]
    fn test_display_renders_code_message_then_hint() {
        // `division_by_zero` (E0019) carries a hint → two lines.
        let e = SemanticError::division_by_zero(Span::dummy());
        let s = e.to_string();
        assert_eq!(
            s,
            "error[E0019]: Division or modulo by zero\n\
             help: Replace the literal `0` divisor, or guard the operation with an `if`."
        );
    }

    #[test]
    fn test_display_without_hint_has_no_help_line() {
        // `break_outside_loop` (E0008) has no hint → single line.
        let e = SemanticError::break_outside_loop(Span::dummy());
        let s = e.to_string();
        assert_eq!(s, "error[E0008]: break outside loop");
        assert!(!s.contains("help:"));
    }

    #[test]
    fn test_def_error_hint_form_sets_some_hint() {
        // A `def_error!`-generated factory with a `hint =` clause sets
        // `Some(hint)` and the right code.
        let e = SemanticError::array_element_unsized(Span::dummy());
        assert_eq!(e.code, ErrorCode::E0001);
        assert!(e.hint.is_some());
    }

    #[test]
    fn test_hints_written_over_several_source_lines_carry_no_run_of_spaces() {
        // A string continued with a missing `\` keeps the next line's indentation
        // inside the sentence the user reads.
        let hints = [
            SemanticError::float_hash_key("f64", "HashMap", Span::dummy()).hint,
            SemanticError::nullable_value_element("P | null", "ArrayList", Span::dummy()).hint,
            SemanticError::ownership_verb_wrong_tier(
                "share",
                "Shared<C>",
                "an owned object",
                Span::dummy(),
            )
            .hint,
            SemanticError::drop_of_nullable("i32[] | null", Span::dummy()).hint,
        ];
        for hint in hints {
            let hint = hint.expect("each of these carries a hint");
            assert!(!hint.contains("  "), "{hint}");
        }
    }

    #[test]
    fn test_def_error_plain_form_sets_none_hint() {
        // A factory with no `hint =` clause leaves `hint` as `None`.
        let e = SemanticError::break_outside_loop(Span::dummy());
        assert!(e.hint.is_none());
    }

    #[test]
    fn test_with_label_appends_label() {
        let e = SemanticError::break_outside_loop(Span::dummy()).with_label(Span::dummy(), "here");
        assert_eq!(e.labels.len(), 1);
        assert_eq!(e.labels[0].1, "here");
    }

    #[test]
    fn test_with_data_replaces_data() {
        let e = SemanticError::break_outside_loop(Span::dummy()).with_data(
            SemanticErrorData::UndefinedName {
                name: "foo".into(),
                kind: NameKind::Variable,
            },
        );
        assert!(matches!(e.data, SemanticErrorData::UndefinedName { .. }));
    }
}
