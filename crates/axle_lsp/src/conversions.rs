//! Conversions between LSP wire types and Axle's internal spans.
//!
//! The forward direction (Axle `Span` → `lsp_types::Range`) lives in
//! [`axle_diagnostics::SourceMap::span_to_lsp_range`]. Here we handle the
//! reverse: an LSP `Position` back to a byte offset inside the
//! rope-backed document, which is what
//! [`axle_sema::span_index::SpanIndex::smallest_enclosing`] expects.
//!
//! **UTF-16 caveat.** The LSP spec mandates UTF-16 code-unit indexing
//! for `Position::character`. For now we treat it as a byte offset
//! within the line — correct for ASCII source, wrong for multi-byte
//! content. Revisit when Axle accepts non-ASCII identifiers or when
//! a test forces us to (see spec §16.4). Rolling out proper UTF-8
//! ↔ UTF-16 bookkeeping is a one-function change in this file.

use axle_diagnostics::source::LspRange as AxleLspRange;
use ropey::Rope;
use tower_lsp::lsp_types::{Position, Range};

/// Convert an LSP position to a byte offset inside the rope.
/// Returns `None` if the position lies past the rope's last line.
pub fn position_to_offset(rope: &Rope, pos: Position) -> Option<u32> {
    let line = pos.line as usize;
    if line >= rope.len_lines() {
        return None;
    }
    let line_start = rope.line_to_byte(line);
    let raw = line_start.checked_add(pos.character as usize)?;
    u32::try_from(raw).ok()
}

/// Adapt `axle_diagnostics::LspRange` to `tower_lsp::lsp_types::Range`.
/// Both are zero-based and half-open — purely a name conversion.
pub fn to_tower_range(r: AxleLspRange) -> Range {
    Range {
        start: Position::new(r.start.line, r.start.character),
        end: Position::new(r.end.line, r.end.character),
    }
}
