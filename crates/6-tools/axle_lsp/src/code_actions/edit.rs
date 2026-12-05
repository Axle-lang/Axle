//! The one door every code action leaves through.
//!
//! A quick fix is a title, a kind, the diagnostic it answers and a
//! single-file edit; building the protocol records by hand at each site
//! repeated the same `WorkspaceEdit` and `CodeAction` literals, each field
//! one more place to forget. [`CodeActionBuilder`] fills the protocol's
//! optional fields once.
//!
//! Entry: a title, a kind and the edits of one file. Exit: a
//! [`CodeAction`] whose `edit` addresses exactly that file.

use std::collections::HashMap;

use tower_lsp::lsp_types::{CodeAction, CodeActionKind, Diagnostic, TextEdit, Url, WorkspaceEdit};

/// A [`WorkspaceEdit`] that applies `edits` to the one document `uri`.
pub(crate) fn one_file(uri: Url, edits: Vec<TextEdit>) -> WorkspaceEdit {
    WorkspaceEdit {
        changes: Some(HashMap::from([(uri, edits)])),
        document_changes: None,
        change_annotations: None,
    }
}

/// How a code action is preferred in the editor's lightbulb.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Preference {
    /// Offered with no ranking claim.
    Unranked,
    /// The fix the editor may apply on "auto fix".
    Preferred,
    /// Explicitly not the preferred fix among its siblings.
    Alternative,
}

/// A code action under construction.
#[derive(Debug)]
pub(crate) struct CodeActionBuilder {
    title: String,
    kind: CodeActionKind,
    diagnostic: Option<Diagnostic>,
    edit: Option<WorkspaceEdit>,
    preference: Preference,
}

impl CodeActionBuilder {
    /// A quick fix (`quickfix`) titled `title`.
    pub(crate) fn quick_fix(title: impl Into<String>) -> Self {
        Self::of_kind(title, CodeActionKind::QUICKFIX)
    }

    /// A refactoring (`refactor`) titled `title`.
    pub(crate) fn refactor(title: impl Into<String>) -> Self {
        Self::of_kind(title, CodeActionKind::REFACTOR)
    }

    fn of_kind(title: impl Into<String>, kind: CodeActionKind) -> Self {
        Self {
            title: title.into(),
            kind,
            diagnostic: None,
            edit: None,
            preference: Preference::Unranked,
        }
    }

    /// Link the action to the diagnostic it answers. The protocol record owns
    /// its copy, so the diagnostic is cloned here.
    pub(crate) fn fixing(mut self, diagnostic: &Diagnostic) -> Self {
        self.diagnostic = Some(diagnostic.clone());
        self
    }

    /// Apply `edits` to the document `uri`.
    pub(crate) fn editing(mut self, uri: &Url, edits: Vec<TextEdit>) -> Self {
        // The `WorkspaceEdit` keys by owned URL, so the borrowed one is copied.
        self.edit = Some(one_file(uri.clone(), edits));
        self
    }

    /// Use an already-built workspace edit.
    pub(crate) fn with_edit(mut self, edit: WorkspaceEdit) -> Self {
        self.edit = Some(edit);
        self
    }

    /// Set how the action ranks among its siblings.
    pub(crate) fn ranked(mut self, preference: Preference) -> Self {
        self.preference = preference;
        self
    }

    /// The finished protocol record.
    pub(crate) fn build(self) -> CodeAction {
        let is_preferred = match self.preference {
            Preference::Unranked => None,
            Preference::Preferred => Some(true),
            Preference::Alternative => Some(false),
        };
        CodeAction {
            title: self.title,
            kind: Some(self.kind),
            diagnostics: self.diagnostic.map(|diagnostic| vec![diagnostic]),
            edit: self.edit,
            is_preferred,
            ..Default::default()
        }
    }
}
