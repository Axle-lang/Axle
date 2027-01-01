//! The errors of a file, the ones an import explains put behind it.
//!
//! An import that leads nowhere leaves its name unknown, and the compiler refuses
//! every place that says it. The author has one thing to fix, so the import is shown
//! and its consequences are not. An import no error is about is not shown: the
//! compiler accepts the program, and the editor does not refuse what it accepts.
//!
//! Entry: a report. Exit: the causes, and the errors none of them explains.

use std::collections::HashSet;

use axle_diagnostics::{SourceId, Span};

use axle_sema::{ErrorCode, SemanticError};

use crate::session::analysis::AnalysisReport;
use crate::session::unresolved_import::UnresolvedImport;

pub(super) struct ExplainedErrors<'a> {
    causes: Vec<&'a UnresolvedImport>,
    /// The errors that have a cause of their own.
    pub(super) others: Vec<&'a SemanticError>,
}

impl<'a> ExplainedErrors<'a> {
    /// The semantic errors of the file `source`.
    pub(super) fn of(report: &'a AnalysisReport, source: SourceId) -> Self {
        let mut explained = Self {
            causes: Vec::new(),
            others: Vec::new(),
        };
        let here = |error: &&SemanticError| error.span.source() == source;
        for error in report.semantic_errors.iter().filter(here) {
            match report.import_behind(error) {
                Some(import) => explained.causes.push(import),
                None => explained.others.push(error),
            }
        }
        explained
    }

    /// Each place to fix once: several names may be lost to one word.
    pub(super) fn causes(&self) -> impl Iterator<Item = &'a UnresolvedImport> + '_ {
        let mut places: HashSet<Span> = HashSet::new();
        self.causes
            .iter()
            .copied()
            .filter(move |import| places.insert(import.at))
    }
}

impl AnalysisReport {
    /// The unresolved import that should have brought the name `error` is about.
    fn import_behind(&self, error: &SemanticError) -> Option<&UnresolvedImport> {
        let is_about_a_name = matches!(
            error.code,
            ErrorCode::E0002 | ErrorCode::E0014 | ErrorCode::E0017
        );
        if !is_about_a_name || self.unresolved_imports.is_empty() {
            return None;
        }
        // Each of these messages quotes the name it is about.
        let mut imports = self.unresolved_imports.iter();
        imports.find(|import| error.message.contains(&format!("`{}`", import.bound)))
    }
}
