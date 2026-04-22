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
//!   `WorkspaceEdit`.
//!
//! What's deliberately absent and deferred to the full spec (L.4+):
//! the `salsa` incremental layer (every request re-runs the full
//! pipeline today), semantic tokens, inlay hints, code actions,
//! error recovery in the parser, and workspace-wide symbols.

pub mod analysis;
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

pub use server::AxleLanguageServer;
