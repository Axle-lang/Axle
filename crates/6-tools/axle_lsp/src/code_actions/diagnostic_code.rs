//! The diagnostic codes a quick fix is wired to.
//!
//! Two namespaces reach the editor as strings: sema's `ErrorCode` (its
//! `stable_id` wire spelling) and the editor lints of [`crate::diagnostics::lints`]. The
//! dispatcher matches this enum, so wiring a code to a fix is one variant and
//! one arm, and a code with no fix is the visible [`DiagnosticCode::Unfixable`]
//! rather than a string that fell through a chain of comparisons.

use tower_lsp::lsp_types::{Diagnostic, NumberOrString};

use axle_sema::ErrorCode;

use crate::diagnostics::lints;

/// What a diagnostic's code means to the code-action dispatcher.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DiagnosticCode {
    /// A local or parameter never read (`axle.unused`).
    UnusedBinding,
    /// A `var` never reassigned (`axle.unused-var`).
    NeverReassignedVar,
    /// An undefined name (`E0002`).
    UndefinedName,
    /// No quick fix is wired to the code, or the diagnostic carries none.
    Unfixable,
}

impl DiagnosticCode {
    /// Classify `diagnostic` by its code.
    pub(crate) fn of(diagnostic: &Diagnostic) -> Self {
        let Some(code) = wire_code(diagnostic) else {
            return Self::Unfixable;
        };
        match code.as_str() {
            lints::UNUSED => Self::UnusedBinding,
            lints::UNUSED_VAR => Self::NeverReassignedVar,
            undefined if undefined == ErrorCode::E0002.stable_id() => Self::UndefinedName,
            _ => Self::Unfixable,
        }
    }
}

/// The code of `diagnostic` in its string spelling.
fn wire_code(diagnostic: &Diagnostic) -> Option<String> {
    match diagnostic.code.as_ref()? {
        NumberOrString::String(code) => Some(code.clone()),
        NumberOrString::Number(code) => Some(code.to_string()),
    }
}
