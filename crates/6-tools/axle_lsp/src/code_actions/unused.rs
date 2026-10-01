//! Quick fixes for the `axle.unused` editor lint (an unused local /
//! parameter the LSP flags via [`crate::lints::UNUSED`]).
//!
//! Two actions, keyed off the lint diagnostic:
//! - **Prefix with `_`** — insert `_` at the binding name, silencing the
//!   lint without removing the binding. Offered for both an unused local
//!   and an unused parameter.
//! - **Remove unused `<name>`** — delete the whole `let … ;` declaration.
//!   Offered only for a local whose declaration-statement span can be
//!   resolved from the HIR; deleting a parameter would change the
//!   signature, so it is out of scope. The action is built only when the
//!   span maps to a well-formed LSP range, never as a half-formed edit.

use std::collections::HashMap;

use tower_lsp::lsp_types::{
    CodeAction, CodeActionKind, Diagnostic, Range, TextEdit, Url, WorkspaceEdit,
};

use axle_diagnostics::{SourceId, Span};
use axle_hir::{walk_hir_program, walk_hir_stmt, HirProgram, HirStmt, HirStmtKind, HirVisit};

use crate::conversions;
use crate::document::Document;

/// Which binding the lint flagged — read from the message wording. A
/// local can be removed outright; a parameter can only be `_`-prefixed.
enum Binding {
    Local,
    Param,
}

/// Build the quick fixes for one `axle.unused` diagnostic. Always offers
/// the `_`-prefix; adds the removal only for a local with a resolvable
/// declaration span.
pub(crate) fn actions(doc: &Document, diag: &Diagnostic, uri: &Url) -> Vec<CodeAction> {
    let Some((name, kind)) = parse_message(&diag.message) else {
        return Vec::new();
    };
    let mut out = vec![prefix_action(diag, uri)];
    if matches!(kind, Binding::Local) {
        if let Some(action) = remove_action(doc, diag, uri, &name) {
            out.push(action);
        }
    }
    out
}

/// Extract the binding name and kind from the lint message
/// (`unused variable \`x\` …` / `unused parameter \`x\` …`). `None` when
/// the phrasing isn't one the lint emits.
fn parse_message(message: &str) -> Option<(String, Binding)> {
    let kind = if message.contains("unused variable") {
        Binding::Local
    } else if message.contains("unused parameter") {
        Binding::Param
    } else {
        return None;
    };
    let start = message.find('`')? + 1;
    let end = message[start..].find('`')? + start;
    let name = message.get(start..end)?.trim();
    if name.is_empty() {
        return None;
    }
    Some((name.to_string(), kind))
}

/// Insert `_` at the start of the binding name. The diagnostic range
/// starts at the name token, so a zero-width insert there prefixes it
/// (`y` → `_y`) and silences the lint while keeping the binding.
fn prefix_action(diag: &Diagnostic, uri: &Url) -> CodeAction {
    let at = diag.range.start;
    let edit = TextEdit {
        range: Range { start: at, end: at },
        new_text: "_".to_string(),
    };
    CodeAction {
        title: "Prefix with `_`".to_string(),
        kind: Some(CodeActionKind::QUICKFIX),
        diagnostics: Some(vec![diag.clone()]),
        edit: Some(single_edit(uri, edit)),
        is_preferred: Some(true),
        ..Default::default()
    }
}

/// Delete the whole `let … ;` declaration of an unused local. The full
/// statement span is read from the HIR (the parser spans a declaration
/// from its `let` keyword through the terminating `;`) and converted to
/// an LSP range. `None` — no action offered — when the current analysis
/// is absent or the statement can't be located, so a removal is only ever
/// surfaced with a well-formed edit.
fn remove_action(doc: &Document, diag: &Diagnostic, uri: &Url, name: &str) -> Option<CodeAction> {
    // The statement span is read at an offset into the live rope, so this
    // reads the current analysis only.
    let (report, analysis) = doc.current_analysis()?;
    let offset = conversions::position_to_offset(&doc.rope, diag.range.start)?;
    let stmt_span = find_decl_span(&analysis.hir, report.source_id, offset, name)?;
    let range = conversions::to_tower_range(report.source_map.span_to_lsp_range(stmt_span)?);
    let edit = TextEdit {
        range,
        new_text: String::new(),
    };
    Some(CodeAction {
        title: format!("Remove unused `{name}`"),
        kind: Some(CodeActionKind::QUICKFIX),
        diagnostics: Some(vec![diag.clone()]),
        edit: Some(single_edit(uri, edit)),
        ..Default::default()
    })
}

/// Span of the `let`/`const` declaration statement that introduces `name`
/// and encloses `offset`, in document `source`. `None` when no such
/// statement exists in the HIR.
fn find_decl_span(hir: &HirProgram, source: SourceId, offset: u32, name: &str) -> Option<Span> {
    let mut finder = DeclFinder {
        source,
        offset,
        name,
        found: None,
    };
    walk_hir_program(&mut finder, hir);
    finder.found
}

struct DeclFinder<'a> {
    source: SourceId,
    offset: u32,
    name: &'a str,
    found: Option<Span>,
}

impl HirVisit for DeclFinder<'_> {
    fn visit_stmt(&mut self, s: &HirStmt) {
        if let HirStmtKind::VariableDecl(decl) = &s.kind {
            if self.found.is_none()
                && s.span.source() == self.source
                && s.span.start() <= self.offset
                && self.offset < s.span.end()
                && decl.name == self.name
            {
                self.found = Some(s.span);
            }
        }
        walk_hir_stmt(self, s);
    }
}

/// Wrap a single edit into a one-file [`WorkspaceEdit`].
fn single_edit(uri: &Url, edit: TextEdit) -> WorkspaceEdit {
    let mut changes = HashMap::new();
    changes.insert(uri.clone(), vec![edit]);
    WorkspaceEdit {
        changes: Some(changes),
        document_changes: None,
        change_annotations: None,
    }
}
