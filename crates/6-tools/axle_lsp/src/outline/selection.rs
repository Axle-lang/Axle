//! `textDocument/selectionRange` handler.
//!
//! For each requested position, build the chain of ever-larger ranges the
//! editor's "expand selection" command steps through: the innermost HIR
//! expression containing the cursor, then each enclosing expression, out
//! to the whole file. HIR expression spans nest properly, so sorting the
//! containing spans by size yields the hierarchy directly.

use std::cmp::Reverse;

use tower_lsp::lsp_types::{Position, Range, SelectionRange};

use axle_hir::expr::HirExpr;
use axle_hir::visitor::{walk_hir_expr, walk_hir_program, HirVisit};

use crate::session::conversions::{position_to_offset, to_tower_range};
use crate::session::document::Document;

/// One [`SelectionRange`] chain per requested position.
pub fn selection_ranges(doc: &Document, positions: &[Position]) -> Vec<SelectionRange> {
    positions
        .iter()
        .map(|&pos| doc.selection_chain(pos))
        .collect()
}

impl Document {
    /// The chain of ever-larger ranges around `pos`, innermost first.
    fn selection_chain(&self, pos: Position) -> SelectionRange {
        let empty = SelectionRange {
            range: Range::new(pos, pos),
            parent: None,
        };
        let Some(report) = self.report.as_ref() else {
            return empty;
        };
        let Some(analysis) = report.analysis.as_ref() else {
            return empty;
        };
        let Some(offset) = position_to_offset(&self.rope, pos) else {
            return empty;
        };

        // Every expression span in the active file that contains the cursor.
        let mut collector = Containing {
            source: report.source_id,
            offset,
            spans: Vec::new(),
        };
        walk_hir_program(&mut collector, &analysis.hir);

        // Largest first, so each node's parent is the next larger range.
        collector
            .spans
            .sort_by_key(|s| Reverse(s.end() - s.start()));
        collector.spans.dedup_by_key(|s| (s.start(), s.end()));

        let mut node: Option<SelectionRange> = None;
        for span in &collector.spans {
            let Some(range) = report
                .source_map
                .span_to_lsp_range(*span)
                .map(to_tower_range)
            else {
                continue;
            };
            node = Some(SelectionRange {
                range,
                parent: node.map(Box::new),
            });
        }
        node.unwrap_or(empty)
    }
}

struct Containing {
    source: axle_diagnostics::SourceId,
    offset: u32,
    spans: Vec<axle_diagnostics::Span>,
}

impl HirVisit for Containing {
    fn visit_expr(&mut self, expr: &HirExpr) {
        let span = expr.span;
        if span.contains(self.source, self.offset) {
            self.spans.push(span);
        }
        walk_hir_expr(self, expr);
    }
}
