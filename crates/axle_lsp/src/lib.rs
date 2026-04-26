//! Axle Language Server.
//!
//! Current scope: pre-salsa MVP covering the P0 feature set from
//! `.claude/docs/specs/12-TOOLING-LSP.md`:
//!
//! - `initialize` / `initialized` / `shutdown`,
//! - `textDocument/{didOpen,didChange,didClose}` with full-text sync,
//! - `textDocument/publishDiagnostics` (lex + parse + sema errors),
//! - `textDocument/hover` — type + kind of the expression at the cursor,
//! - `textDocument/definition` — navigate to the source of locals,
//!   params, functions, methods, fields, types,
//! - `textDocument/documentSymbol` — outline (classes, structs,
//!   enums, interfaces, top-level functions),
//! - `textDocument/completion` — keywords + stdlib exports + user
//!   symbols, no context detection yet,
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
//! - `textDocument/codeAction` — quick fixes for `E0002` via
//!   Levenshtein-closest user-declared symbol,
//! - `workspace/symbol` — fuzzy-filtered symbols across every open
//!   document.
//!
//! What's deliberately absent and deferred to Phase 5 of the spec:
//! the `salsa` incremental layer (every request re-runs the full
//! pipeline today), error recovery in the parser (sema bails on the
//! first error, though `last_good_analysis` keeps hover/completion
//! alive while the user edits through a break), the VSCode
//! extension, and a source-formatter crate.

pub mod analysis;
pub mod code_actions;
pub mod completion;
pub mod conversions;
pub mod diagnostics;
pub mod document;
pub mod document_symbols;
pub mod goto;
pub mod hover;
pub mod inlay_hints;
pub mod logging;
pub mod references;
pub mod rename;
pub mod semantic_tokens;
pub mod server;
pub mod signature_help;
pub mod stdlib;
pub mod workspace_symbols;

pub use server::AxleLanguageServer;
