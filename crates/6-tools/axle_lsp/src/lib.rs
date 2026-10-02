//! Layer: L4 — Handlers — user entry points.
//! Depends on: axle_common (L1), axle_diagnostics (L1), axle_ast (L1), axle_hir (L1), axle_lexer (L2), axle_parser (L2), axle_project (L3), axle_fmt (L3), axle_sema (L2), axle_stdlib (L3), axle_runtime (L3), axle_stdlib_drift (L4).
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
//!   params, functions, methods, fields, types,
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
//!   of the local / param / function under the cursor,
//! - `textDocument/{prepareRename,rename}` — validates identifier
//!   syntax, refuses stdlib / synthetic ctors, emits a single-file
//!   `WorkspaceEdit`,
//! - `textDocument/inlayHint` — `: T` labels on `let` declarations,
//!   filtered to the visible range,
//! - `textDocument/semanticTokens/full` — one token per classified
//!   HIR expression (VARIABLE, PARAMETER, FUNCTION, METHOD, PROPERTY,
//!   TYPE, STRING, NUMBER) in LSP delta-compressed form,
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
//! What is deliberately absent:
//! the `salsa` incremental layer (every request re-runs the full
//! pipeline), error recovery in the parser (sema bails on the
//! first error, though `last_good_analysis` keeps name-level completion
//! alive while the user edits through a break), and a source-formatter
//! crate.

pub mod analysis;
pub mod call_hierarchy;
pub(crate) mod capabilities;
pub mod code_actions;
pub mod code_actions_gen;
pub mod code_lens;
pub mod completion;
pub(crate) mod conversions;
pub mod diagnostics;
pub(crate) mod dispatch;
pub mod doc_comments;
pub mod document;
pub mod document_link;
pub mod document_symbols;
pub mod folding;
pub mod goto;
pub mod highlight;
pub mod hover;
pub(crate) mod hover_docs;
pub(crate) mod hover_keyword;
pub(crate) mod imports;
pub mod inlay_hints;
pub mod lints;
pub mod logging;
pub(crate) mod memory;
pub mod references;
pub mod rename;
pub mod render;
pub(crate) mod requests;
pub(crate) mod requests_nav;
pub mod selection;
pub mod semantic_tokens;
pub mod server;
pub mod signature_help;
pub mod stdlib;
pub mod type_hierarchy;
pub mod type_nav;
pub(crate) mod type_refs;
pub mod workspace_symbols;

pub use server::AxleLanguageServer;
