//! `textDocument/inlayHint` handler.
//!
//! Emits a type hint for every `let` / `const` declaration **whose type
//! is inferred** (no explicit annotation) in the requested range.
//! Placement: immediately before the `=` sign of the statement, so a
//! `let x = 1;` gets rendered as `let x[: i32] = 1;`. A declaration that
//! already spells its type (`let x : i64 = 1;`) gets **no** hint — the
//! `: T` would just duplicate the annotation already on screen. When no
//! `=` is present (pattern decl, ignored by the MVP) the hint is skipped.
//!
//! Filters to the requested range so scrolling long files doesn't
//! ask the sema for thousands of hints per viewport.

use crate::conversions::to_tower_range;
use crate::document::Document;
use axle_diagnostics::Span;
use axle_hir::{walk_hir_program, HirBlock, HirFunction, HirStmt, HirStmtKind, HirVisit};
use ropey::Rope;
use tower_lsp::lsp_types::{InlayHint, InlayHintKind, InlayHintLabel, Position, Range};

pub fn hints_in_range(doc: &Document, range: Range) -> Vec<InlayHint> {
    let Some(report) = &doc.report else {
        return Vec::new();
    };
    let Some(analysis) = &report.analysis else {
        return Vec::new();
    };

    let mut collector = Collector {
        hints: Vec::new(),
        rope: &doc.rope,
        visible_start: position_to_byte_offset(&doc.rope, range.start),
        visible_end: position_to_byte_offset(&doc.rope, range.end),
        source_map: &report.source_map,
        hir: &analysis.hir,
    };
    walk_hir_program(&mut collector, &analysis.hir);
    // A given anchor (`=` of a declaration) must carry at most one hint.
    // Dedupe by position so nothing can stack `: T : T` at the same spot.
    collector
        .hints
        .sort_by_key(|h| (h.position.line, h.position.character));
    collector
        .hints
        .dedup_by_key(|h| (h.position.line, h.position.character));
    collector.hints
}

fn position_to_byte_offset(rope: &Rope, pos: Position) -> u32 {
    let line = pos.line as usize;
    if line >= rope.len_lines() {
        return rope.len_bytes() as u32;
    }
    let line_start = rope.line_to_byte(line);
    u32::try_from(line_start + pos.character as usize).unwrap_or(u32::MAX)
}

struct Collector<'a> {
    hints: Vec<InlayHint>,
    rope: &'a Rope,
    visible_start: u32,
    visible_end: u32,
    source_map: &'a axle_diagnostics::SourceMap,
    hir: &'a axle_hir::HirProgram,
}

impl<'a> HirVisit for Collector<'a> {
    fn visit_function(&mut self, f: &HirFunction) {
        axle_hir::walk_hir_function(self, f);
    }

    fn visit_block(&mut self, b: &HirBlock) {
        axle_hir::walk_hir_block(self, b);
    }

    fn visit_stmt(&mut self, s: &HirStmt) {
        if let HirStmtKind::VariableDecl(decl) = &s.kind {
            if s.span.start() >= self.visible_end || s.span.end() <= self.visible_start {
                return;
            }
            if let Some(hint) = build_hint(s.span, &decl.ty, self.rope, self.source_map, self.hir) {
                self.hints.push(hint);
            }
        }
        axle_hir::walk_hir_stmt(self, s);
    }
}

fn build_hint(
    stmt_span: Span,
    ty: &axle_hir::HirType,
    rope: &Rope,
    source_map: &axle_diagnostics::SourceMap,
    hir: &axle_hir::HirProgram,
) -> Option<InlayHint> {
    // Find the byte offset of the first `=` inside the statement.
    let snippet = rope_slice(rope, stmt_span.start(), stmt_span.end())?;
    let eq_off = snippet.find('=')?;
    // Skip a declaration that already carries an explicit type: in the
    // `let`/`const` grammar the only `:` before the `=` is the
    // type-annotation separator (`let x : i64 = …`). Inferred
    // declarations (`let x = …`) have none, and only those get a hint —
    // otherwise the label would just echo the type already on screen.
    if snippet.get(..eq_off).is_some_and(|head| head.contains(':')) {
        return None;
    }
    let anchor_byte = stmt_span.start() + u32::try_from(eq_off).unwrap_or(0);

    let anchor_span = Span::with_source(stmt_span.source(), anchor_byte, anchor_byte);
    let pos = source_map.span_to_lsp_range(anchor_span)?.start;
    let ty_str = crate::render::render_type(hir, ty);

    let range_start = to_tower_range(source_map.span_to_lsp_range(anchor_span)?).start;
    // Position must point at the `=` so the hint renders just before it.
    let _ = pos;

    Some(InlayHint {
        position: Position {
            line: range_start.line,
            character: range_start.character,
        },
        label: InlayHintLabel::String(format!(": {} ", ty_str)),
        kind: Some(InlayHintKind::TYPE),
        text_edits: None,
        tooltip: None,
        padding_left: None,
        padding_right: None,
        data: None,
    })
}

fn rope_slice(rope: &Rope, start: u32, end: u32) -> Option<String> {
    let s = start as usize;
    let e = end as usize;
    if e > rope.len_bytes() {
        return None;
    }
    Some(rope.byte_slice(s..e).to_string())
}
