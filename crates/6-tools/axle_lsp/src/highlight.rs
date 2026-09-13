//! `textDocument/documentHighlight` handler.
//!
//! Highlights every occurrence of the symbol under the cursor *within the
//! current document*. Reuses the reference classifier + collector
//! (`references`), then keeps only the spans belonging to the active
//! file's source — document highlight is, by definition, single-document
//! (cross-file occurrences are surfaced by `references` instead).

use tower_lsp::lsp_types::{DocumentHighlight, DocumentHighlightKind, Position};

use axle_diagnostics::{SourceMap, Span};

use crate::conversions::{position_to_offset, to_tower_range};
use crate::document::Document;
use crate::references::{classify_cursor, collect_reference_spans, declaration_span, RefTarget};

/// Occurrences of the symbol at `position` in `doc`, for the active file.
///
/// The binding declaration is painted by [`decl_kind`]; every use is
/// `READ`. Bare-local assignment writes (`x = …`) can't be told apart
/// from reads — `HirLValue` carries no source span — so they surface as
/// `READ` like any other use.
pub fn highlights_at(doc: &Document, position: Position) -> Option<Vec<DocumentHighlight>> {
    let report = doc.report.as_ref()?;
    let analysis = report.analysis.as_ref()?;
    let offset = position_to_offset(&doc.rope, position)?;
    let node = analysis
        .span_index
        .smallest_enclosing(report.source_id, offset)?;
    let target = classify_cursor(&analysis.hir, node)?;

    let mut out = Vec::new();
    if let Some(decl) = declaration_span(&analysis.hir, &report.source_map, target) {
        if decl.source() == report.source_id {
            push(&mut out, decl, decl_kind(target), &report.source_map);
        }
    }
    for span in collect_reference_spans(&analysis.hir, &report.source_map, target, false) {
        if span.source() == report.source_id {
            push(
                &mut out,
                span,
                DocumentHighlightKind::READ,
                &report.source_map,
            );
        }
    }
    Some(out)
}

/// The kind to paint a target's declaration with: a local / parameter
/// binding is a `WRITE`; a function header carries no value semantics,
/// so it stays `TEXT`.
fn decl_kind(target: RefTarget) -> DocumentHighlightKind {
    match target {
        RefTarget::Local { .. } | RefTarget::Param { .. } => DocumentHighlightKind::WRITE,
        RefTarget::Function(_)
        | RefTarget::Method { .. }
        | RefTarget::Field { .. }
        | RefTarget::Type(_) => DocumentHighlightKind::TEXT,
    }
}

fn push(out: &mut Vec<DocumentHighlight>, span: Span, kind: DocumentHighlightKind, sm: &SourceMap) {
    if let Some(range) = sm.span_to_lsp_range(span) {
        out.push(DocumentHighlight {
            range: to_tower_range(range),
            kind: Some(kind),
        });
    }
}
