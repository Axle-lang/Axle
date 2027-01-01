//! `textDocument/inlayHint` handler.
//!
//! Emits two hint families, both filtered to the requested range so
//! scrolling a long file doesn't ask for thousands of hints per viewport:
//!
//! - **Type hints** on every `let` / `const` declaration **whose type is
//!   inferred** (no explicit annotation). Placement: immediately before
//!   the `=`, so `let x = 1;` renders as `let x[: i32] = 1;`. A
//!   declaration that already spells its type (`let x : i64 = 1;`) gets
//!   none — the `: T` would just echo the annotation. A declaration with
//!   no `=` (a pattern binding) gets none.
//! - **Type hints** on every **lambda parameter whose type is inferred**
//!   (no `: T` spelled in source), placed immediately after the parameter
//!   name so `(x) => …` renders as `(x[: T]) => …`. A parameter that
//!   already spells its type (`(x: i32) => …`) gets none, for the same
//!   reason the annotated `let` does. A lambda is hoisted to a top-level
//!   function and appears at its use site as a `FnValue` (non-capturing)
//!   or `Closure` (capturing): the inferred parameter types are read off
//!   that callee, and the `(params)` head is scanned from the reference's
//!   span to anchor each hint and to spot the explicit `:`. The guard that
//!   the span begins with `(` keeps a bare named-function value
//!   (`let g = foo;`), which shares the `FnValue` kind, off this path.
//! - **Parameter-name hints** at call sites, one `name:` per positional
//!   argument, placed immediately before the argument and the `mut` or
//!   `own` that hands it over. Emitted for free-function and method calls;
//!   [`CallArguments`] leaves out the receiver sema puts first, which a
//!   static method does not have, so argument i lines up with user
//!   parameter i. An argument that already spells the name of its
//!   parameter (`draw(level)`, `draw(self.level)`) gets none, because the
//!   label would repeat what is on screen. Names and arguments are zipped, so
//!   only the overlapping prefix is labelled: a partially typed call
//!   (`add(1` against `fn add(a, b)`) still labels `a:` while an
//!   unresolved callee never mislabels a slot — name i always maps to the
//!   user-facing parameter i. A constructor / trait / builtin call is
//!   left alone (no single resolvable callee or ambiguous indices). The
//!   client gates these behind `axle.inlayHints.parameterNames`.

use ropey::Rope;
use tower_lsp::lsp_types::{InlayHint, InlayHintKind, InlayHintLabel, Position, Range};

use axle_diagnostics::{SourceId, Span};
use axle_hir_core::ids::FunctionId;

use axle_hir::expr::{HirCallExpr, HirCallTarget, HirExpr, HirExprKind};
use axle_hir::program::{HirFunction, HirParameter};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind, HirVariableDecl};
use axle_hir::visitor::{walk_hir_program, HirVisit};

use axle_lexer::{SpannedToken, Token};

use crate::hover::render;
use crate::session::conversions;
use crate::session::document::Document;
use crate::signature_help::call_site::CallArguments;

mod anchors;
use anchors::{lambda_param_region, name_end_anchor, position_at, rope_slice, starts_with_paren};

pub fn hints_in_range(doc: &Document, range: Range) -> Vec<InlayHint> {
    let Some(report) = &doc.report else {
        return Vec::new();
    };
    let Some(analysis) = &report.analysis else {
        return Vec::new();
    };

    let tokens = doc.code_tokens();
    let mut collector = Collector {
        hints: Vec::new(),
        rope: &doc.rope,
        visible_start: position_to_byte_offset(&doc.rope, range.start),
        visible_end: position_to_byte_offset(&doc.rope, range.end),
        source_map: &report.source_map,
        hir: &analysis.hir,
        source: report.source_id,
        tokens: &tokens,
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

/// Byte offset of an LSP position, with the document end as the fallback
/// for a position past the last line (the visible range is clamped to the
/// buffer either way). Delegates to `conversions::position_to_offset` so
/// the UTF-16 `character` column is decoded to a UTF-8 byte column — adding
/// it raw drifts every hint after the first multi-byte char on a line.
fn position_to_byte_offset(rope: &Rope, pos: Position) -> u32 {
    conversions::position_to_offset(rope, pos)
        .unwrap_or_else(|| u32::try_from(rope.len_bytes()).unwrap_or(u32::MAX))
}

struct Collector<'a> {
    hints: Vec<InlayHint>,
    rope: &'a Rope,
    visible_start: u32,
    visible_end: u32,
    source_map: &'a axle_diagnostics::SourceMap,
    hir: &'a axle_hir::program::HirProgram,
    /// The document the hints are requested for. The program HIR also holds
    /// sibling project modules and synthesised stdlib/generic bodies; their
    /// declarations carry a different `SourceId`, and their byte offsets —
    /// compared raw against this document's viewport — would otherwise leak
    /// a `: T` hint mis-anchored into the open file.
    source: SourceId,
    /// The tokens of the document.
    tokens: &'a [SpannedToken],
}

impl<'a> HirVisit for Collector<'a> {
    fn visit_function(&mut self, f: &HirFunction) {
        // A body of another file holds no hint of this one, and a project holds
        // many of them for the few on screen.
        if f.body.span.source() == self.source {
            axle_hir::visitor::walk_hir_function(self, f);
        }
    }

    fn visit_block(&mut self, b: &HirBlock) {
        axle_hir::visitor::walk_hir_block(self, b);
    }

    fn visit_stmt(&mut self, s: &HirStmt) {
        if let HirStmtKind::VariableDecl(decl) = &s.kind {
            // Only annotate declarations from the requested document. A decl
            // from a sibling module / synthesised body carries a foreign
            // `SourceId`, so its byte offsets don't address this rope and the
            // hint would land at a meaningless position.
            if s.span.source() != self.source
                || s.span.start() >= self.visible_end
                || s.span.end() <= self.visible_start
            {
                return;
            }
            if let Some(hint) = self.declaration_hint(s.span, decl) {
                self.hints.push(hint);
            }
        }
        axle_hir::visitor::walk_hir_stmt(self, s);
    }

    fn visit_expr(&mut self, e: &HirExpr) {
        // A call from this document, overlapping the viewport, can carry
        // parameter-name hints. The same `SourceId` / range guard as the
        // declaration path keeps a sibling-module call's offsets from
        // anchoring a hint into this rope.
        if e.span.source() == self.source
            && e.span.start() < self.visible_end
            && e.span.end() > self.visible_start
        {
            match &e.kind {
                HirExprKind::Call(call) => self.collect_param_hints(call),
                // A lambda is hoisted to a top-level function and referenced
                // here as a `FnValue` (non-capturing) or `Closure`
                // (capturing); its inferred parameter types live on that
                // callee, surfaced as `: T` hints on the source head.
                HirExprKind::FnValue(fid) => self.collect_hoisted_lambda_hints(e.span, *fid),
                HirExprKind::Closure(c) => self.collect_hoisted_lambda_hints(e.span, c.fid),
                // No other kind carries a hint of its own; its children are
                // reached by the walk below.
                _ => {}
            }
        }
        axle_hir::visitor::walk_hir_expr(self, e);
    }
}

impl<'a> Collector<'a> {
    /// The `name:` hints of a call. A target with no named parameters, or several
    /// candidates, gets no hint.
    fn collect_param_hints(&mut self, call: &HirCallExpr) {
        let names = match &call.target {
            HirCallTarget::Function(id) => self.hir.try_function(*id).map(render::param_names),
            HirCallTarget::Method { class, method } => {
                let callee = self.hir.resolve_method(*class, *method);
                callee.map(render::param_names)
            }
            HirCallTarget::TraitMethod {
                trait_id,
                method_index,
            } => {
                let contract = self.hir.trait_method_at(*trait_id, *method_index);
                contract.map(|m| render::names_of(&m.params))
            }
            HirCallTarget::Builtin(_)
            | HirCallTarget::Constructor(_)
            | HirCallTarget::VectorBuiltin { .. }
            | HirCallTarget::Indirect(_)
            | HirCallTarget::Import(_) => return,
        };
        if let Some(names) = names {
            self.label_arguments(&names, CallArguments::of(call, self.hir).written());
        }
    }

    /// One `name:` hint per argument that has a parameter to name. The shorter
    /// side bounds the pairs, so `add(1` against `fn add(a, b)` still shows `a:`.
    fn label_arguments(&mut self, names: &[String], arguments: &[HirExpr]) {
        for (name, argument) in names.iter().zip(arguments) {
            let is_written_here = argument.span.source() == self.source;
            if name.is_empty() || !is_written_here || self.spells(argument.span, name) {
                continue;
            }
            self.hints.extend(self.param_hint(name, argument.span));
        }
    }

    /// Whether the code at `span` is the word `name`, or a path that ends on it.
    fn spells(&self, span: Span, name: &str) -> bool {
        let first = self.first_token_at(span.start());
        let written = self.tokens.iter().skip(first);
        let words = written.take_while(|token| token.span.start() < span.end());
        let mut last = None;
        for token in words {
            match &token.token {
                Token::Identifier(word) => last = Some(word.as_str()),
                Token::SelfKw | Token::Dot | Token::ColonColon | Token::Mut | Token::Own => {}
                _ => return false,
            }
        }
        last == Some(name)
    }

    /// Where the argument whose value starts at `value` starts, the `mut` or `own`
    /// before it included.
    fn argument_start(&self, value: u32) -> u32 {
        let before = self.first_token_at(value).checked_sub(1);
        match before.and_then(|at| self.tokens.get(at)) {
            Some(word) if matches!(word.token, Token::Mut | Token::Own) => word.span.start(),
            Some(_) | None => value,
        }
    }

    fn first_token_at(&self, byte: u32) -> usize {
        self.tokens
            .partition_point(|token| token.span.start() < byte)
    }

    /// Emit `: T` type hints for a lambda hoisted to the top-level function
    /// `fid` and referenced at `lambda_span` (a `FnValue` / `Closure`). The
    /// same node kinds also back a bare named-function value
    /// (`let g = foo;`), whose span is an identifier rather than a `(…)`
    /// head — so a leading `(` is required before scanning, and the source
    /// parameter list must line up one-for-one with the callee's, so a hint
    /// is never anchored onto an unrelated `(` further down the line (a
    /// capturing closure's synthetic env slot, a nearby call).
    fn collect_hoisted_lambda_hints(&mut self, lambda_span: Span, fid: FunctionId) {
        if lambda_span.source() != self.source || !starts_with_paren(self.rope, lambda_span.start())
        {
            return;
        }
        let Some(callee) = self.hir.try_function(fid) else {
            return;
        };
        let Some((region, region_start)) = lambda_param_region(self.rope, lambda_span.start())
        else {
            return;
        };
        let segments: Vec<&str> = region.split(',').collect();
        if segments.len() != callee.params.len() {
            return;
        }
        let mut seg_start = 0usize;
        for (param, segment) in callee.params.iter().zip(&segments) {
            if !segment.contains(':') {
                if let Some(anchor) = name_end_anchor(segment, seg_start, region_start) {
                    if let Some(hint) = self.lambda_type_hint(param, anchor) {
                        self.hints.push(hint);
                    }
                }
            }
            seg_start += segment.len() + 1; // +1 for the `,` delimiter
        }
    }

    /// A zero-width `: T` hint anchored just past a lambda parameter's
    /// name. `None` when the anchor byte can't be mapped to an LSP
    /// position.
    fn lambda_type_hint(&self, param: &HirParameter, anchor_byte: u32) -> Option<InlayHint> {
        if param.ty.contains_error() {
            return None;
        }
        let position = position_at(self.source_map, self.source, anchor_byte)?;
        let ty_str = render::render_type(self.hir, &param.ty);
        Some(InlayHint {
            position,
            label: InlayHintLabel::String(format!(": {}", ty_str)),
            kind: Some(InlayHintKind::TYPE),
            text_edits: None,
            tooltip: None,
            padding_left: None,
            padding_right: None,
            data: None,
        })
    }

    /// A zero-width `name:` hint anchored where the argument starts, padded
    /// on the right so it reads `name: value`. `None` when the argument
    /// span can't be mapped to an LSP position.
    fn param_hint(&self, name: &str, arg_span: Span) -> Option<InlayHint> {
        let start = self.argument_start(arg_span.start());
        let position = position_at(self.source_map, arg_span.source(), start)?;
        Some(InlayHint {
            position,
            label: InlayHintLabel::String(format!("{}:", name)),
            kind: Some(InlayHintKind::PARAMETER),
            text_edits: None,
            tooltip: None,
            padding_left: None,
            padding_right: Some(true),
            data: None,
        })
    }
}

impl Collector<'_> {
    /// A `: T` type hint on an inferred `let` / `const` declaration, anchored
    /// just before the assignment `=`. `None` when the declaration has no
    /// initializer, already spells its type, has one the compiler could not
    /// resolve, or the anchor can't be mapped to an LSP position.
    fn declaration_hint(&self, stmt_span: Span, decl: &HirVariableDecl) -> Option<InlayHint> {
        if decl.ty.contains_error() {
            return None;
        }
        // Anchor the hint just before the assignment `=`, bounding the search to the
        // declaration's left-hand side (statement start to initializer start), so a
        // `=` inside an RHS string literal past `lhs_end` is never mistaken for it.
        // Without an initializer there is no `=`, hence no hint.
        let lhs_end = decl.init.as_ref().map(|e| e.span.start())?;
        let head = rope_slice(self.rope, stmt_span.start(), lhs_end)?;
        let eq_off = head.find('=')?;
        // Skip a declaration that already carries an explicit type: in the
        // `let`/`const` grammar the only `:` before `=` is the annotation
        // separator, and inferred declarations have none — only those get a hint,
        // else the label would echo the type already on screen.
        if head.get(..eq_off).is_some_and(|h| h.contains(':')) {
            return None;
        }
        // A zero-width span at the `=` byte; the hint renders just before it.
        // Drop the hint (rather than mis-anchor at column 0) if the offset
        // can't be represented — unreachable for a real LHS, but cheap.
        let anchor_byte = stmt_span.start() + u32::try_from(eq_off).ok()?;
        let position = position_at(self.source_map, stmt_span.source(), anchor_byte)?;
        let ty_str = render::render_type(self.hir, &decl.ty);

        Some(InlayHint {
            position,
            label: InlayHintLabel::String(format!(": {} ", ty_str)),
            kind: Some(InlayHintKind::TYPE),
            text_edits: None,
            tooltip: None,
            padding_left: None,
            padding_right: None,
            data: None,
        })
    }
}
