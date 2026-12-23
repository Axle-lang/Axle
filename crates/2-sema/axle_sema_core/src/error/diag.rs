//! `SemanticError` — the diagnostic value passed up through
//! `Result<_, Vec<SemanticError>>`.
//!
//! The [`def_error!`] macro declared here is the canonical way to add a new
//! factory: it generates the constructor body and keeps the message format
//! string colocated with the function signature. Bespoke factories (multi-line
//! text, runtime-computed type names, etc.) stay hand-written in their themed
//! `msg/*.rs` module.

use std::collections::HashSet;
use std::fmt;

use serde::{Deserialize, Serialize};

use axle_diagnostics::Span;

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

/// The note under a primary span whose error names none: a pointer, not a
/// sentence, so the header message is never printed twice.
pub const DEFAULT_PRIMARY_LABEL: &str = "here";

/// Semantic error with optional hint and additional labeled spans.
#[derive(Debug, Clone)]
pub struct SemanticError {
    pub code: ErrorCode,
    pub message: String,
    /// Primary span — where the diagnostic "points at" for `--> file:line:col`
    /// reporting.
    pub span: Span,
    pub hint: Option<String>,
    /// The short note written under the primary span's underline. It says what
    /// that piece of source *is* (`moved here`, `used here`), never the message
    /// again, which the report header already carries. `None` renders as
    /// [`DEFAULT_PRIMARY_LABEL`].
    pub primary_label: Option<String>,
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
pub fn program_start_span() -> Span {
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
            primary_label: None,
            labels: Vec::new(),
            data: SemanticErrorData::None,
        }
    }

    /// Set the `help: …` line shown after the report.
    pub fn with_hint(mut self, hint: impl Into<String>) -> Self {
        self.hint = Some(hint.into());
        self
    }

    /// Set the short note written under the primary span (see
    /// [`SemanticError::primary_label`]).
    pub fn with_primary_label(mut self, label: impl Into<String>) -> Self {
        self.primary_label = Some(label.into());
        self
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

    /// Keep the first of each diagnostic of `errors[from..]` said twice: same
    /// code, same span, same words. Two faults met at one span differ in their
    /// words, and both stay.
    pub fn drop_repeats(errors: &mut Vec<Self>, from: usize) {
        let mut seen = HashSet::new();
        let recent = errors.split_off(from.min(errors.len()));
        errors.extend(
            recent
                .into_iter()
                .filter(|e| seen.insert((e.code, e.span, e.message.clone()))),
        );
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
/// Four shapes:
///
/// ```text
/// def_error!(name(arg: ty, …) = E0001, "format {arg}");
/// def_error!(name(arg: ty, …) = E0001, "msg", hint = "hint");
/// def_error!(name(arg: ty, …) = E0001, "msg", label = "note under the span");
/// def_error!(name(arg: ty, …) = E0001, "msg", label = "note", hint = "hint");
/// ```
///
/// In every shape the format string captures the function arguments
/// directly (Rust 2021 implicit format-arg capture); `span: Span`
/// is appended automatically as the trailing positional parameter.
macro_rules! def_error {
    ($name:ident($($arg:ident : $ty:ty),* $(,)?) = $code:ident, $fmt:literal $(,)?) => {
        pub fn $name($($arg: $ty,)* span: ::axle_diagnostics::Span) -> Self {
            Self::new($crate::error::ErrorCode::$code, format!($fmt), span)
        }
    };
    (
        $name:ident($($arg:ident : $ty:ty),* $(,)?) = $code:ident,
        $fmt:literal,
        hint = $hint:literal $(,)?
    ) => {
        pub fn $name($($arg: $ty,)* span: ::axle_diagnostics::Span) -> Self {
            Self::new($crate::error::ErrorCode::$code, format!($fmt), span)
                .with_hint(format!($hint))
        }
    };
    (
        $name:ident($($arg:ident : $ty:ty),* $(,)?) = $code:ident,
        $fmt:literal,
        label = $label:literal $(,)?
    ) => {
        pub fn $name($($arg: $ty,)* span: ::axle_diagnostics::Span) -> Self {
            Self::new($crate::error::ErrorCode::$code, format!($fmt), span)
                .with_primary_label(format!($label))
        }
    };
    (
        $name:ident($($arg:ident : $ty:ty),* $(,)?) = $code:ident,
        $fmt:literal,
        label = $label:literal,
        hint = $hint:literal $(,)?
    ) => {
        pub fn $name($($arg: $ty,)* span: ::axle_diagnostics::Span) -> Self {
            Self::new($crate::error::ErrorCode::$code, format!($fmt), span)
                .with_primary_label(format!($label))
                .with_hint(format!($hint))
        }
    };
}

pub(crate) use def_error;

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;

    use super::*;

    fn here() -> Span {
        Span::new(0, 1)
    }

    fn there() -> Span {
        Span::new(5, 6)
    }

    fn reported(message: &str, span: Span) -> SemanticError {
        SemanticError::new(ErrorCode::E0001, message, span)
    }

    #[test]
    fn test_drop_repeats_keeps_one_of_each_and_the_order_they_came_in() {
        let mut errors = vec![
            reported("a", here()),
            reported("b", here()),
            reported("a", here()),
            reported("a", there()),
        ];
        SemanticError::drop_repeats(&mut errors, 0);
        let left: Vec<_> = errors
            .iter()
            .map(|e| (e.message.as_str(), e.span))
            .collect();
        assert_eq!(left, [("a", here()), ("b", here()), ("a", there())]);
    }

    #[test]
    fn test_drop_repeats_leaves_what_came_before_the_mark_alone() {
        let mut errors = vec![
            reported("a", here()),
            reported("a", here()),
            reported("a", here()),
            reported("a", here()),
        ];
        SemanticError::drop_repeats(&mut errors, 2);
        assert_eq!(errors.len(), 3, "two before the mark, one of the two after");
    }

    #[test]
    fn test_drop_repeats_from_past_the_end_changes_nothing() {
        let mut errors = vec![reported("a", here())];
        SemanticError::drop_repeats(&mut errors, 4);
        assert_eq!(errors.len(), 1);
    }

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
        // `type_mismatch` carries no hint → single line.
        let e = SemanticError::type_mismatch("plain message", Span::dummy());
        let s = e.to_string();
        assert_eq!(s, "error[E0001]: plain message");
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
        let e = SemanticError::drop_insertion_without_escape_verdict(Span::dummy());
        assert!(e.hint.is_none());
    }

    #[test]
    fn test_with_label_appends_label() {
        let e = SemanticError::break_outside_loop(Span::dummy()).with_label(Span::dummy(), "here");
        assert_eq!(e.labels.len(), 1);
        assert_eq!(e.labels[0].1, "here");
    }

    // The factory takes `(written, callee)` and the message names the callee first,
    // so the reader sees which function was called before the label that is wrong.
    #[test]
    fn test_argument_name_unknown_message_names_the_callee_before_the_label() {
        let e = SemanticError::argument_name_unknown("celles", "checker", Span::dummy());
        assert_eq!(e.code, ErrorCode::E0745);
        assert_eq!(e.message, "`checker` has no parameter named `celles`");
    }

    #[test]
    fn test_argument_name_mismatch_message_states_both_names_at_one_position() {
        let e = SemanticError::argument_name_mismatch(2, "b", "a", Span::dummy());
        assert_eq!(e.code, ErrorCode::E0745);
        assert_eq!(e.message, "Argument 2 is named `b`, but parameter 2 is `a`");
    }

    #[test]
    fn test_shift_count_too_wide_message_states_count_type_and_range_in_order() {
        let e = SemanticError::shift_count_too_wide(32, 32, "i32", Span::dummy());
        assert_eq!(e.code, ErrorCode::E0001);
        assert_eq!(
            e.message,
            "Shift count 32 is out of range for `i32`, which accepts counts below 32"
        );
    }

    #[test]
    fn test_layout_not_promised_message_names_the_operation_then_the_type() {
        let e = SemanticError::layout_not_promised("sizeof", "Point", Span::dummy());
        assert_eq!(e.code, ErrorCode::E0752);
        assert_eq!(
            e.message,
            "`sizeof` needs a promised layout, but `Point` does not have one"
        );
    }

    #[test]
    fn test_duplicate_declaration_factory_is_e0003_with_the_name() {
        let e = SemanticError::duplicate_declaration("x", Span::dummy());
        assert_eq!(e.code, ErrorCode::E0003);
        assert_eq!(e.message, "Duplicate declaration: x");
    }

    #[test]
    fn test_every_sampled_factory_has_a_nonempty_message_and_a_round_tripping_code() {
        let errors = [
            SemanticError::argument_name_unknown("a", "f", Span::dummy()),
            SemanticError::argument_name_mismatch(1, "a", "b", Span::dummy()),
            SemanticError::shift_count_too_wide(9, 8, "u8", Span::dummy()),
            SemanticError::layout_not_promised("offsetof", "Point", Span::dummy()),
            SemanticError::duplicate_declaration("x", Span::dummy()),
        ];
        for e in errors {
            assert!(!e.message.is_empty(), "{e:?}");
            assert_eq!(
                ErrorCode::from_stable_id(e.code.stable_id()),
                Some(e.code),
                "{e:?}"
            );
        }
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
