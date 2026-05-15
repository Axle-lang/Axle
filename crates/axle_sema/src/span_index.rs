//! Span → HIR-node index built after analysis.
//!
//! The LSP server answers `hover`, `go to definition`, and `find
//! references` by mapping a cursor position (line, character) onto
//! the smallest HIR node whose span contains it. Doing that walk
//! for every request would cost O(n) per keystroke; instead we
//! precompute a BTreeMap at build time: key is
//! `(SourceId, byte_offset)`, value is the [`HirNodeId`] that owns
//! the smallest span starting at that offset.
//!
//! The BTreeMap's ordering lets the LSP resolver use
//! `range(..=cursor).last()` to find the innermost enclosing node
//! in O(log n). Pair it with the node's stored span to check
//! `end > cursor` and the lookup is complete.

use axle_diagnostics::{SourceId, Span};
use axle_hir::{
    walk_hir_expr, walk_hir_program, walk_hir_stmt, HirExpr, HirNodeId, HirProgram, HirStmt,
    HirVisit,
};
use std::collections::BTreeMap;

/// One entry in the index.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpanEntry {
    pub node: HirNodeId,
    pub end: u32,
}

/// Byte-offset → node index into a [`HirProgram`].
///
/// Build with [`SpanIndex::build`]; query with
/// [`SpanIndex::smallest_enclosing`].
#[derive(Debug, Default, Clone)]
pub struct SpanIndex {
    /// Sorted by `(SourceId, start)`. Multiple nodes can share the
    /// same start (e.g. a binary and its left operand); we keep
    /// each of them — `smallest_enclosing` filters by end on the
    /// way out.
    entries: BTreeMap<(SourceId, u32), Vec<SpanEntry>>,
}

impl SpanIndex {
    /// Walk `program` and record every `HirExpr`'s span. Statement
    /// nodes don't carry a `HirNodeId` so they don't show up here
    /// (their enclosing function / block span is derivable from
    /// their first expression child).
    pub fn build(program: &HirProgram) -> Self {
        let mut v = Collector {
            entries: BTreeMap::new(),
        };
        walk_hir_program(&mut v, program);
        Self { entries: v.entries }
    }

    /// Return the innermost HIR node whose span contains the
    /// `(source, byte_offset)` cursor position.
    ///
    /// Walks the reverse range from the cursor back to the
    /// beginning and returns the first entry whose span encloses
    /// the offset. The BTreeMap is keyed by `(source, start)`, so
    /// reverse iteration visits decreasing `start` — the first hit
    /// is the one with the start closest to the cursor, which by
    /// construction has the tightest span. Output-sensitive:
    /// typically O(1) entries, O(depth) for deeply nested scrutinees.
    pub fn smallest_enclosing(&self, source: SourceId, offset: u32) -> Option<HirNodeId> {
        for (&(src, start), bucket) in self.entries.range(..=(source, offset)).rev() {
            if src != source {
                // Hit a different source — no further entries match.
                break;
            }
            // Multiple nodes can share the same start (a binary and
            // its left operand both begin at the same byte). Pick
            // the tightest among the bucket — HIR spans always nest
            // properly, so within one bucket "smallest end" is
            // equivalent to "innermost".
            if start > offset {
                continue;
            }
            let mut best: Option<(u32, HirNodeId)> = None;
            for entry in bucket {
                if entry.end > offset {
                    match best {
                        Some((best_end, _)) if best_end <= entry.end => {}
                        _ => best = Some((entry.end, entry.node)),
                    }
                }
            }
            if let Some((_, node)) = best {
                return Some(node);
            }
        }
        None
    }

    /// Number of recorded entries — useful for tests and metrics.
    pub fn len(&self) -> usize {
        self.entries.values().map(|b| b.len()).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

struct Collector {
    entries: BTreeMap<(SourceId, u32), Vec<SpanEntry>>,
}

impl Collector {
    fn record(&mut self, span: Span, node: HirNodeId) {
        if span.source().is_anonymous() {
            return;
        }
        self.entries
            .entry((span.source(), span.start()))
            .or_default()
            .push(SpanEntry {
                node,
                end: span.end(),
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
    use super::*;
    use axle_diagnostics::Span;
    use axle_hir::{
        FunctionId, HirBlock, HirExpr, HirExprKind, HirFunction, HirNodeId, HirProgram, HirStmt,
        HirStmtKind, HirType,
    };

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
            kind: axle_hir::HirFunctionKind::Free,
            id: FunctionId::new(0),
            name: "f".into(),
            params: vec![],
            return_type: HirType::I32,
            body,
            throws: vec![],
            is_async: false,
            is_native: false,
            locals: vec![],
            span: sp(src, 0, 8),
            fp_mode: axle_hir::FpMode::default(),
            may_throw: false,
            uses_arena: false,
            ctor_inits_all: false,
            effective_return_type: HirType::Unit,
            inline_hint: axle_hir::InlineHint::default(),
        };
        let mut p = HirProgram::new();
        p.push_function(f);

        let idx = SpanIndex::build(&p);
        assert_eq!(idx.len(), 1);
        assert_eq!(idx.smallest_enclosing(src, 6), Some(HirNodeId::new(1)));
        // Offset outside the literal → None.
        assert!(idx.smallest_enclosing(src, 100).is_none());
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
            kind: axle_hir::HirFunctionKind::Free,
            id: FunctionId::new(0),
            name: "f".into(),
            params: vec![],
            return_type: HirType::I32,
            body,
            throws: vec![],
            is_async: false,
            is_native: false,
            locals: vec![],
            span: Span::new(0, 2),
            fp_mode: axle_hir::FpMode::default(),
            may_throw: false,
            uses_arena: false,
            ctor_inits_all: false,
            effective_return_type: HirType::Unit,

            inline_hint: axle_hir::InlineHint::default(),
        };
        let mut p = HirProgram::new();
        p.push_function(f);

        let idx = SpanIndex::build(&p);
        assert!(idx.is_empty());
    }
}
