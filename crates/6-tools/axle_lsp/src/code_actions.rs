//! `textDocument/codeAction` handler.
//!
//! The dispatcher: each diagnostic is classified by [`DiagnosticCode`] and
//! handed to the module that owns its fixes —
//!
//! - [`undefined_name`] — `E0002`: add an import, or replace a typo with a
//!   name in scope;
//! - [`unused`] — `axle.unused`: prefix with `_`, or remove the declaration;
//! - [`var_let`] — `axle.unused-var`: turn a never-reassigned `var` into `let`.
//!
//! Generative fixes (fill arguments, generate a constructor, implement trait
//! methods) are driven by the cursor, not by a diagnostic, and live in
//! [`generate`]. Every action leaves through
//! [`edit::CodeActionBuilder`], so each one is a single-file `WorkspaceEdit`.

mod binding_site;
mod diagnostic_code;
pub(crate) mod edit;
pub mod generate;
pub(crate) mod local_scope;
mod undefined_name;
mod unused;
mod var_let;

use tower_lsp::lsp_types::{CodeActionOrCommand, CodeActionParams};

use crate::session::document::Document;
use diagnostic_code::DiagnosticCode;

pub fn actions(doc: &Document, params: &CodeActionParams) -> Vec<CodeActionOrCommand> {
    let uri = &params.text_document.uri;
    let mut out = Vec::new();
    for diag in &params.context.diagnostics {
        let fixes = match DiagnosticCode::of(diag) {
            DiagnosticCode::UnusedBinding => unused::actions(doc, diag, uri),
            DiagnosticCode::NeverReassignedVar => var_let::actions(doc, diag, uri),
            DiagnosticCode::UndefinedName => undefined_name::actions(doc, diag, uri),
            DiagnosticCode::Unfixable => Vec::new(),
        };
        out.extend(fixes.into_iter().map(CodeActionOrCommand::CodeAction));
    }
    // Cursor-driven fixes are collected independently of the diagnostics.
    out.extend(generate::context_actions(doc, params));
    out
}
