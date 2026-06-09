//! `textDocument/documentHighlight` handler.
//!
//! Highlights every occurrence of the symbol under the cursor *within the
//! current document*. Reuses the reference classifier + collector
//! (`references`), then keeps only the spans belonging to the active
//! file's source — document highlight is, by definition, single-document
//! (cross-file occurrences are surfaced by `references` instead).

use crate::conversions::{position_to_offset, to_tower_range};
use crate::document::Document;
use crate::references::{classify_cursor, collect_reference_spans};
use tower_lsp::lsp_types::{DocumentHighlight, DocumentHighlightKind, Position};

/// Occurrences of the symbol at `position` in `doc`, for the active file.
pub fn highlights_at(doc: &Document, position: Position) -> Option<Vec<DocumentHighlight>> {
    let report = doc.report.as_ref()?;
    let analysis = report.analysis.as_ref()?;
    let offset = position_to_offset(&doc.rope, position)?;
    let node = analysis
        .span_index
        .smallest_enclosing(report.source_id, offset)?;
    let target = classify_cursor(&analysis.hir, node)?;

    let out = collect_reference_spans(&analysis.hir, target, true)
        .into_iter()
        .filter(|span| span.source() == report.source_id)
        .filter_map(|span| {
            Some(DocumentHighlight {
                range: to_tower_range(report.source_map.span_to_lsp_range(span)?),
                kind: Some(DocumentHighlightKind::TEXT),
            })
        })
        .collect();
    Some(out)
}
