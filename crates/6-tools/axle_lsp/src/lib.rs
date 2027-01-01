//! Layer: L4 — Handlers — user entry points.
//! Depends on: axle_common (L0), axle_diagnostics (L0), axle_ast (L1), axle_hir (L1), axle_hir_exports (L1), axle_hir_core (L0), axle_sema_facts (L2), axle_lexer (L2), axle_parser (L2), axle_project (L3), axle_fmt (L3), axle_sema (L2), axle_stdlib (L3), axle_runtime (L3), axle_stdlib_drift (L4).
//!
//! Axle Language Server.
//!
//! Backed by a full-pipeline re-analysis on every change (no incremental
//! cache). It implements:
//!
//! - `initialize` / `initialized` / `shutdown`,
//! - `textDocument/{didOpen,didChange,didClose}` with full-text sync,
//! - `textDocument/publishDiagnostics` (lex + parse + sema errors),
//! - `textDocument/hover` — type + kind of the expression at the
//!   cursor, plus the `/** … */` documentation of the declaration it
//!   refers to (user code recovered from source; stdlib symbols from
//!   the embedded metadata), with `@param` / `@return` / `@throws`
//!   rendered,
//! - `textDocument/definition` — navigate to the source of locals,
//!   params, functions, methods, fields, types, and of every word of a
//!   `use` path,
//! - `textDocument/documentSymbol` — outline (classes, structs,
//!   enums, traits, top-level functions),
//! - `textDocument/completion` — context-aware (member / scoped-path /
//!   import / type / `new` / bare-identifier); proposes in-scope
//!   locals + params, user declarations, keywords, snippets, and the
//!   stdlib surface (with doc tooltips). Falls back to the last good
//!   analysis so symbols persist while the file is mid-edit,
//! - `textDocument/signatureHelp` — active-parameter-aware signature
//!   rendering for a containing `Call` expression,
//! - `textDocument/references` — full-HIR walk collecting every use
//!   of the local / param / function / method / field / type under
//!   the cursor, across the project unit,
//! - `textDocument/{prepareRename,rename}` — validates identifier
//!   syntax, refuses stdlib / synthetic ctors and name collisions,
//!   emits a `WorkspaceEdit` grouping the edits per document URI of
//!   the project unit,
//! - `textDocument/inlayHint` — `: T` labels on `let` declarations,
//!   filtered to the visible range,
//! - `textDocument/semanticTokens/full` — the role of every word, literal
//!   and annotation of the text in LSP delta-compressed form, one role per
//!   meaning whatever the place it is written in,
//! - `textDocument/codeAction` — quick fixes for `E0002`: auto-import
//!   (`use std::…::Name;`) when the name is a stdlib export, plus the
//!   Levenshtein-closest user-declared symbol for typos,
//! - `workspace/symbol` — fuzzy-filtered symbols across every open
//!   document.
//!
//! Analysis is project-aware: the active file's import closure (sibling
//! modules, `axle.toml` path dependencies) is compiled as one unit, so
//! `use crate::…` resolves and navigation crosses files.
//!
//! What is deliberately absent: the `salsa` incremental layer (every
//! re-analysis runs the full pipeline over a rope snapshot). The pipeline
//! itself recovers at every stage, and `last_good_analysis` keeps name-level
//! completion alive while the user edits through a break.

pub mod code_actions;
pub mod completion;
pub mod diagnostics;
pub mod formatting;
pub mod hover;
pub mod inlay_hints;
pub mod semantic_tokens;
pub mod signature_help;

mod navigation;
mod outline;
mod server;
mod session;

pub use diagnostics::lints;
pub use hover::{doc_comments, render};
pub use navigation::{
    call_hierarchy, goto, highlight, identifier_at, references, rename, rename_plan,
    type_hierarchy, type_nav,
};
pub use outline::{code_lens, document_symbols, folding, selection, workspace_symbols};
pub use server::{logging, AxleLanguageServer};
pub use session::{analysis, document, stdlib};
