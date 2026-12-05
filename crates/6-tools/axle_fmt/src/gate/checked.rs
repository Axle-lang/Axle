//! The checked door: formatted text a driver may write without a second look.
//!
//! [`crate::format_source`] returns whatever the layout produced. This door
//! returns text only after it has proved three things: the source is inside
//! the budget, the output carries the same tokens and comments (what that
//! comparison erases and cannot see is in [`crate::gate::identity`]), and formatting the output again changes nothing. A
//! driver that writes a file takes its text from here, so a formatter defect
//! becomes a refusal instead of a rewritten file.
//!
//! Entry: source, config and budget. Exit: an [`Outcome`], which a caller
//! must look at.

use std::fmt::{self, Display, Formatter};

use crate::config::FmtConfig;
use crate::edits::edit::EditScript;
use crate::error::FmtError;
use crate::gate::budget::{BudgetExceeded, FormatBudget};
use crate::gate::identity::{verify_identity, IdentityDrift};
use crate::lower::UnusableSpan;
use crate::render;

/// A formatted text that passed every check, with the edits that produce it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Formatted {
    /// The whole formatted text.
    pub text: String,
    /// The minimal line edits from the source to `text`.
    pub edits: EditScript,
}

/// Why a source was left alone.
#[derive(Debug, Clone)]
pub enum Refusal {
    /// The source does not lex or parse.
    Source(Vec<FmtError>),
    /// The request crossed its budget.
    Budget(BudgetExceeded),
    /// The lowering had to copy a source range verbatim and the range does not
    /// address the source, so the text it produced is missing that construct.
    UnusableSpan {
        /// First byte of the range.
        start: u32,
        /// One past the last byte of the range.
        end: u32,
    },
    /// The formatted text is not the same program.
    Drift(IdentityDrift),
    /// The formatted text does not parse.
    OutputDoesNotParse(Vec<FmtError>),
    /// Formatting the formatted text changes it again.
    Unstable {
        /// First line (0-based) where the second pass differs from the first.
        first_line: usize,
    },
}

impl Display for Refusal {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Refusal::Source(errors) | Refusal::OutputDoesNotParse(errors) => {
                let described: Vec<String> = errors.iter().map(ToString::to_string).collect();
                write!(f, "{}", described.join("; "))
            }
            Refusal::Budget(exceeded) => write!(f, "{exceeded}"),
            Refusal::UnusableSpan { start, end } => write!(
                f,
                "the source range {start}..{end} cannot be copied verbatim"
            ),
            Refusal::Drift(drift) => write!(f, "formatting would change the program: {drift}"),
            Refusal::Unstable { first_line } => {
                write!(
                    f,
                    "formatting is not stable, line {} moves again",
                    first_line + 1
                )
            }
        }
    }
}

/// The verdict of one format request.
#[derive(Debug, Clone)]
#[must_use = "an outcome that is never read leaves a refusal unreported"]
pub enum Outcome {
    /// The source is already formatted.
    Unchanged,
    /// The source changes, and the new text is proven.
    Changed(Formatted),
    /// The source is left as it is.
    Refused(Refusal),
}

/// Format `source` and prove the result before returning it.
pub fn format_checked(source: &str, cfg: &FmtConfig, budget: &FormatBudget) -> Outcome {
    match run(source, cfg, budget) {
        Ok(outcome) => outcome,
        Err(refusal) => Outcome::Refused(refusal),
    }
}

fn run(source: &str, cfg: &FmtConfig, budget: &FormatBudget) -> Result<Outcome, Refusal> {
    budget.admit(source).map_err(Refusal::Budget)?;
    let rendered = render(source, cfg).map_err(Refusal::Source)?;
    if let Some(UnusableSpan { start, end }) = rendered.span_fault {
        return Err(Refusal::UnusableSpan { start, end });
    }
    let text = rendered.text;
    budget.check_time().map_err(Refusal::Budget)?;
    if text == source {
        return Ok(Outcome::Unchanged);
    }
    verify_identity(source, &text, cfg).map_err(Refusal::Drift)?;
    budget.check_time().map_err(Refusal::Budget)?;
    let again = render(&text, cfg).map_err(Refusal::OutputDoesNotParse)?;
    if let Some(UnusableSpan { start, end }) = again.span_fault {
        return Err(Refusal::UnusableSpan { start, end });
    }
    let again = again.text;
    if again != text {
        let first_line = text
            .lines()
            .zip(again.lines())
            .position(|(a, b)| a != b)
            .unwrap_or_else(|| text.lines().count().min(again.lines().count()));
        return Err(Refusal::Unstable { first_line });
    }
    let edits = EditScript::between(source, &text);
    Ok(Outcome::Changed(Formatted { text, edits }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run_default(source: &str) -> Outcome {
        format_checked(source, &FmtConfig::default(), &FormatBudget::default())
    }

    #[test]
    fn test_format_checked_reports_changed_text_with_edits_that_reproduce_it() {
        let source = "fn f( ) : void {return;}\n";
        match run_default(source) {
            Outcome::Changed(formatted) => {
                assert_eq!(formatted.edits.apply(source), formatted.text);
                assert!(formatted.text.contains("return;"));
            }
            other => panic!("expected a change, got {other:?}"),
        }
    }

    #[test]
    fn test_format_checked_already_formatted_source_is_unchanged() {
        let source = "fn f() : void {\n    return;\n}\n";
        assert!(matches!(run_default(source), Outcome::Unchanged));
    }

    #[test]
    fn test_format_checked_refuses_source_that_does_not_parse() {
        assert!(matches!(
            run_default("fn f( {"),
            Outcome::Refused(Refusal::Source(_))
        ));
    }

    #[test]
    fn test_format_checked_refuses_a_source_over_the_budget() {
        let tiny = FormatBudget {
            max_source_bytes: 4,
            deadline: None,
        };
        let outcome = format_checked("fn f() : void {}\n", &FmtConfig::default(), &tiny);
        assert!(matches!(
            outcome,
            Outcome::Refused(Refusal::Budget(BudgetExceeded::Source { .. }))
        ));
    }

    #[test]
    fn test_refusal_unusable_span_names_the_range_not_a_token() {
        let refusal = Refusal::UnusableSpan { start: 5, end: 2 };
        assert_eq!(
            refusal.to_string(),
            "the source range 5..2 cannot be copied verbatim"
        );
    }

    #[test]
    fn test_format_checked_keeps_crlf_endings() {
        let source = "fn f( ) : void {return;}\r\n";
        match run_default(source) {
            Outcome::Changed(formatted) => {
                assert!(formatted.text.contains("\r\n"));
                assert!(!formatted.text.replace("\r\n", "").contains('\n'));
            }
            other => panic!("expected a change, got {other:?}"),
        }
    }

    #[test]
    fn test_format_checked_crlf_source_already_formatted_is_unchanged() {
        let source = "fn f() : void {\r\n    return;\r\n}\r\n";
        assert!(matches!(run_default(source), Outcome::Unchanged));
    }
}
