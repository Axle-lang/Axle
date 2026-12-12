//! `textDocument/foldingRange` handler.
//!
//! Folds every multi-line HIR block in the active file — function bodies
//! and the bodies of control-flow constructs (`if` / `while` / `for` /
//! `match` arms, …), which all lower to a `HirBlock`. A block that opens
//! and closes on the same line yields no fold.

use std::collections::HashSet;

use tower_lsp::lsp_types::{FoldingRange, FoldingRangeKind};

use axle_hir::stmt::HirBlock;
use axle_hir::visitor::{walk_hir_block, walk_hir_program, HirVisit};

use crate::session::document::Document;

/// Folding ranges for `doc`'s active file.
pub fn folding_ranges(doc: &Document) -> Vec<FoldingRange> {
    let Some(report) = doc.report.as_ref() else {
        return Vec::new();
    };
    let Some(analysis) = report.analysis.as_ref() else {
        return Vec::new();
    };
    let mut collector = BlockCollector {
        source: report.source_id,
        source_map: &report.source_map,
        seen: HashSet::new(),
        ranges: Vec::new(),
    };
    walk_hir_program(&mut collector, &analysis.hir);
    collector.ranges
}

struct BlockCollector<'a> {
    source: axle_diagnostics::SourceId,
    source_map: &'a axle_diagnostics::SourceMap,
    seen: HashSet<(u32, u32)>,
    ranges: Vec<FoldingRange>,
}

impl BlockCollector<'_> {
    fn add(&mut self, span: axle_diagnostics::Span) {
        if span.source() != self.source {
            return;
        }
        let Some(range) = self.source_map.span_to_lsp_range(span) else {
            return;
        };
        // A fold only makes sense when the block spans more than one line.
        if range.end.line <= range.start.line {
            return;
        }
        if !self.seen.insert((range.start.line, range.end.line)) {
            return;
        }
        self.ranges.push(FoldingRange {
            start_line: range.start.line,
            start_character: None,
            end_line: range.end.line,
            end_character: None,
            kind: Some(FoldingRangeKind::Region),
            collapsed_text: None,
        });
    }
}

impl HirVisit for BlockCollector<'_> {
    fn visit_block(&mut self, b: &HirBlock) {
        self.add(b.span);
        walk_hir_block(self, b);
    }
}
