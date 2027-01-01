//! Span → HIR-node index built after analysis.
//!
//! The LSP server answers `hover`, `go to definition`, and `find
//! references` by mapping a cursor position (line, character) onto
//! the smallest HIR node whose span contains it. Doing that walk
//! for every request would cost O(n) per keystroke; instead we
//! list the spans once, sorted by where they start, and search the list.
//!
//! The list is flat because a server keeps one per program it holds: a tree of
//! buckets would pay an allocation for nearly every expression of the program.

use axle_diagnostics::{SourceId, Span};
use axle_hir_core::ids::HirNodeId;

use crate::expr::HirExpr;
use crate::program::HirProgram;
use crate::stmt::HirStmt;
use crate::visitor::{walk_hir_expr, walk_hir_program, walk_hir_stmt, HirVisit};

/// One entry in the index.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpanEntry {
    pub source: SourceId,
    pub start: u32,
    pub end: u32,
    pub node: HirNodeId,
}

/// Byte-offset → node index into a [`HirProgram`].
///
/// Build with [`SpanIndex::build`]; query with
/// [`SpanIndex::smallest_enclosing`].
#[derive(Debug, Default, Clone)]
pub struct SpanIndex {
    /// Sorted by `(source, start)`; nodes that share a start (a binary and its left
    /// operand) stand in walk order.
    entries: Vec<SpanEntry>,
}

impl SpanIndex {
    /// Walk `program` and record every `HirExpr`'s span. Statement
    /// nodes don't carry a `HirNodeId` so they don't show up here
    /// (their enclosing function / block span is derivable from
    /// their first expression child).
    pub fn build(program: &HirProgram) -> Self {
        let mut collector = Collector {
            entries: Vec::new(),
        };
        walk_hir_program(&mut collector, program);
        let mut entries = collector.entries;
        entries.sort_by_key(|entry| (entry.source, entry.start));
        entries.shrink_to_fit();
        Self { entries }
    }

    /// Return the innermost HIR node whose span contains the
    /// `(source, byte_offset)` cursor position.
    ///
    /// Spans nest, so the enclosing one that starts closest to the cursor is the
    /// innermost, and among those that share that start the one that ends first
    /// is.
    pub fn smallest_enclosing(&self, source: SourceId, offset: u32) -> Option<HirNodeId> {
        let started = self
            .entries
            .partition_point(|entry| (entry.source, entry.start) <= (source, offset));
        let mut best: Option<&SpanEntry> = None;
        for entry in self.entries.iter().take(started).rev() {
            let is_past_the_answer = best.is_some_and(|found| found.start != entry.start);
            if entry.source != source || is_past_the_answer {
                break;
            }
            if entry.end <= offset {
                continue;
            }
            // Going backwards, `<=` leaves the first recorded of two equal spans.
            if best.is_none_or(|found| entry.end <= found.end) {
                best = Some(entry);
            }
        }
        best.map(|entry| entry.node)
    }

    /// Number of recorded entries — useful for tests and metrics.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

struct Collector {
    entries: Vec<SpanEntry>,
}

impl Collector {
    fn record(&mut self, span: Span, node: HirNodeId) {
        if span.source().is_anonymous() {
            return;
        }
        self.entries.push(SpanEntry {
            source: span.source(),
            start: span.start(),
            end: span.end(),
            node,
        });
    }
}

impl HirVisit for Collector {
    fn visit_expr(&mut self, expr: &HirExpr) {
        self.record(expr.span, expr.id);
        walk_hir_expr(self, expr);
    }

    fn visit_stmt(&mut self, stmt: &HirStmt) {
        // Statements don't carry HirNodeIds, but we still recurse so
        // the expressions inside them land in the index.
        walk_hir_stmt(self, stmt);
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{FunctionId, HirNodeId};
    use axle_hir_core::ty::HirType;
    use axle_hir_core::verdict::HirFunctionKind;

    use super::*;
    use crate::expr::{HirExpr, HirExprKind};
    use crate::program::{HirFunction, HirProgram};
    use crate::stmt::{HirBlock, HirStmt, HirStmtKind};

    fn sp(src: SourceId, a: u32, b: u32) -> Span {
        Span::with_source(src, a, b)
    }

    #[test]
    fn empty_program_is_empty_index() {
        let p = HirProgram::new();
        let idx = SpanIndex::build(&p);
        assert!(idx.is_empty());
    }

    #[test]
    fn smallest_enclosing_finds_innermost() {
        let src = SourceId::new(0);
        // fn f() { return 42; } — the return expr is the IntLiteral
        // at span [5..7]. The enclosing function's body isn't
        // indexed (statements don't carry ids), so the smallest
        // enclosing at offset 6 is the int literal itself.
        let lit = HirExpr::new(
            HirNodeId::new(1),
            sp(src, 5, 7),
            HirType::I32,
            HirExprKind::IntLiteral(42),
        );
        let stmt = HirStmt::new(HirStmtKind::Return(Some(lit)), sp(src, 0, 8));
        let body = HirBlock::new(vec![stmt], sp(src, 0, 8));
        let f = HirFunction {
            kind: HirFunctionKind::Free,
            id: FunctionId::new(0),
            name: "f".into(),
            return_type: HirType::I32,
            body,
            span: sp(src, 0, 8),
            ..Default::default()
        };
        let mut p = HirProgram::new();
        p.push_function(f);

        let idx = SpanIndex::build(&p);
        assert_eq!(idx.len(), 1);
        assert_eq!(idx.smallest_enclosing(src, 6), Some(HirNodeId::new(1)));
        // Offset outside the literal → None.
        assert!(idx.smallest_enclosing(src, 100).is_none());
    }

    fn entry(source: u32, start: u32, end: u32, node: u32) -> SpanEntry {
        SpanEntry {
            source: SourceId::new(source),
            start,
            end,
            node: HirNodeId::new(node),
        }
    }

    /// `a + b` beside `c`, in a second file that also holds something: the operand
    /// wins over the operation it starts, the gap belongs to the operation, and a
    /// place after every span belongs to nothing.
    #[test]
    fn smallest_enclosing_tells_apart_spans_that_share_a_start() {
        let index = SpanIndex {
            entries: vec![
                entry(0, 0, 90, 9),
                entry(1, 0, 5, 1),
                entry(1, 0, 1, 2),
                entry(1, 0, 1, 3),
                entry(1, 4, 5, 4),
            ],
        };
        let here = SourceId::new(1);
        assert_eq!(index.smallest_enclosing(here, 0), Some(HirNodeId::new(2)));
        assert_eq!(index.smallest_enclosing(here, 2), Some(HirNodeId::new(1)));
        assert_eq!(index.smallest_enclosing(here, 4), Some(HirNodeId::new(4)));
        assert_eq!(index.smallest_enclosing(here, 7), None);
    }

    #[test]
    fn anonymous_spans_are_skipped() {
        // A synthetic expression with SourceId::ANONYMOUS shouldn't
        // pollute the index.
        let lit = HirExpr::new(
            HirNodeId::new(0),
            Span::new(0, 1), // ANONYMOUS source
            HirType::I32,
            HirExprKind::IntLiteral(1),
        );
        let stmt = HirStmt::new(HirStmtKind::Return(Some(lit)), Span::new(0, 2));
        let body = HirBlock::new(vec![stmt], Span::new(0, 2));
        let f = HirFunction {
            kind: HirFunctionKind::Free,
            id: FunctionId::new(0),
            name: "f".into(),
            return_type: HirType::I32,
            body,
            span: Span::new(0, 2),
            ..Default::default()
        };
        let mut p = HirProgram::new();
        p.push_function(f);

        let idx = SpanIndex::build(&p);
        assert!(idx.is_empty());
    }
}
