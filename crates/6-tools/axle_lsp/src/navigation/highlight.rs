//! `textDocument/documentHighlight` handler.
//!
//! Highlights every occurrence of the symbol under the cursor *within the
//! current document*. Reuses the reference classifier + collector
//! (`references`), then keeps only the spans belonging to the active
//! file's source — document highlight is, by definition, single-document
//! (cross-file occurrences are surfaced by `references` instead).

use tower_lsp::lsp_types::{DocumentHighlight, DocumentHighlightKind, Position};

use axle_diagnostics::Span;

use super::references::{classify_cursor, RefTarget};
use super::unit_view::UnitView;
use crate::session::conversions::{position_to_offset, to_tower_range};
use crate::session::document::Document;

/// Occurrences of the symbol at `position` in `doc`, for the active file.
///
/// The binding declaration is painted by [`RefTarget::declaration_highlight_kind`]; every use is
/// `READ`. Bare-local assignment writes (`x = …`) can't be told apart
/// from reads — `HirLValue` carries no source span — so they surface as
/// `READ` like any other use.
pub fn highlights_at(doc: &Document, position: Position) -> Option<Vec<DocumentHighlight>> {
    let report = doc.report.as_ref()?;
    let analysis = report.analysis.as_ref()?;
    let unit = UnitView::of_report(report)?;
    let offset = position_to_offset(&doc.rope, position)?;
    let node = analysis
        .span_index
        .smallest_enclosing(report.source_id, offset)?;
    let target = classify_cursor(unit.hir, node)?;

    let mut out = Vec::new();
    if let Some(decl) = target.declaration_name_span(&unit) {
        if decl.source() == report.source_id {
            out.extend(unit.highlight(decl, target.declaration_highlight_kind()));
        }
    }
    for span in target.reference_spans(&unit, false) {
        if span.source() == report.source_id {
            out.extend(unit.highlight(span, DocumentHighlightKind::READ));
        }
    }
    Some(out)
}

impl RefTarget {
    /// The kind to paint the target's declaration with: a local / parameter
    /// binding is a `WRITE`; a function header carries no value semantics,
    /// so it stays `TEXT`.
    fn declaration_highlight_kind(&self) -> DocumentHighlightKind {
        match *self {
            RefTarget::Local { .. } | RefTarget::Param { .. } => DocumentHighlightKind::WRITE,
            RefTarget::Function(_)
            | RefTarget::Method { .. }
            | RefTarget::Field { .. }
            | RefTarget::Type(_) => DocumentHighlightKind::TEXT,
        }
    }
}

impl UnitView<'_> {
    /// The highlight of `span`, `None` when the source map has no editor
    /// position for it.
    fn highlight(&self, span: Span, kind: DocumentHighlightKind) -> Option<DocumentHighlight> {
        let range = self.source_map.span_to_lsp_range(span)?;
        Some(DocumentHighlight {
            range: to_tower_range(range),
            kind: Some(kind),
        })
    }
}
