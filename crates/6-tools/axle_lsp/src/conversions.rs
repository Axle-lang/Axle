//! Conversions between LSP wire types and Axle's internal spans.
//!
//! The forward direction (Axle `Span` → `lsp_types::Range`) lives in
//! [`axle_diagnostics::SourceMap::span_to_lsp_range`]. Here we handle the
//! reverse: an LSP `Position` back to a byte offset inside the
//! rope-backed document, which is what
//! [`axle_hir::span_index::SpanIndex::smallest_enclosing`] expects.
//!
//! `Position::character` is a UTF-16 code-unit column (the LSP 3.17
//! default encoding); it is converted to a UTF-8 byte column through
//! [`axle_diagnostics::source::column_utf16_to_bytes`], the symmetric
//! inverse of the forward direction's `character` encoding.

use ropey::Rope;
use tower_lsp::lsp_types::{Position, Range, Url};

use axle_diagnostics::source::{column_utf16_to_bytes, LspRange as AxleLspRange};
use axle_diagnostics::{SourceId, SourceMap};

/// Convert an LSP position to a byte offset inside the rope.
/// Returns `None` if the position lies past the rope's last line.
/// `pos.character` is interpreted as a UTF-16 code-unit column.
pub fn position_to_offset(rope: &Rope, pos: Position) -> Option<u32> {
    let line = pos.line as usize;
    if line >= rope.len_lines() {
        return None;
    }
    let line_start = rope.line_to_byte(line);
    let line_text = rope.line(line).to_string();
    let col_bytes = column_utf16_to_bytes(&line_text, pos.character) as usize;
    let raw = line_start.checked_add(col_bytes)?;
    u32::try_from(raw).ok()
}

/// The editor URI for a span's source file, looked up in the
/// (multi-file) source map. Returns `None` for the anonymous source id or
/// a path that isn't an absolute file path. Lets navigation resolve a
/// target that lives in a different project file.
pub fn uri_for_source(source_map: &SourceMap, source: SourceId) -> Option<Url> {
    let file = source_map.file(source)?;
    Url::from_file_path(&file.path).ok()
}

/// Adapt `axle_diagnostics::LspRange` to `tower_lsp::lsp_types::Range`.
/// Both are zero-based and half-open — purely a name conversion.
pub fn to_tower_range(r: AxleLspRange) -> Range {
    Range {
        start: Position::new(r.start.line, r.start.character),
        end: Position::new(r.end.line, r.end.character),
    }
}
