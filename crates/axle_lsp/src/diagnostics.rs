//! L.0: empty placeholder. L.2 will render `SemanticError` / `ParseError` /
//! `LexError` into `lsp_types::Diagnostic` via `SourceMap::span_to_lsp_range`.

use tower_lsp::lsp_types::Diagnostic;

/// Diagnostics for L.0 are always empty — clients must still receive a
/// `publishDiagnostics` on open/change so they clear any prior state.
pub fn empty() -> Vec<Diagnostic> {
    Vec::new()
}
