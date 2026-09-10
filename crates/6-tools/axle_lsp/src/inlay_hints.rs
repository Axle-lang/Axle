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
//!   argument, placed immediately before the argument. Emitted for both
//!   free-function and instance-method calls: an instance method's
//!   receiver sits at `args[0]` (sema prepends it, mirroring the
//!   synthetic `self` at `params[0]`), so it is skipped and argument i
//!   lines up with user parameter i. Names and arguments are zipped, so
//!   only the overlapping prefix is labelled: a partially typed call
//!   (`add(1` against `fn add(a, b)`) still labels `a:` while an
//!   unresolved callee never mislabels a slot — name i always maps to the
//!   user-facing parameter i. A constructor / trait / builtin call is
//!   left alone (no single resolvable callee or ambiguous indices). The
//!   client gates these behind `axle.inlayHints.parameterNames`.

use ropey::Rope;
use tower_lsp::lsp_types::{InlayHint, InlayHintKind, InlayHintLabel, Position, Range};

use axle_diagnostics::{SourceId, Span};
use axle_hir::naming;
use axle_hir::{
    walk_hir_program, FunctionId, HirBlock, HirCallExpr, HirCallTarget, HirExpr, HirExprKind,
    HirFunction, HirLambda, HirParameter, HirStmt, HirStmtKind, HirTypeDef, HirVisit, TypeId,
};

use crate::conversions::{self, to_tower_range};
use crate::document::Document;
use crate::{render, signature_help};

mod anchors;
use anchors::{build_hint, lambda_param_region, name_end_anchor, starts_with_paren};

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
        source: report.source_id,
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
    hir: &'a axle_hir::HirProgram,
    /// The document the hints are requested for. The program HIR also holds
    /// sibling project modules and synthesised stdlib/generic bodies; their
    /// declarations carry a different `SourceId`, and their byte offsets —
    /// compared raw against this document's viewport — would otherwise leak
    /// a `: T` hint mis-anchored into the open file.
    source: SourceId,
}

impl<'a> HirVisit for Collector<'a> {
    fn visit_function(&mut self, f: &HirFunction) {
        axle_hir::walk_hir_function(self, f);
    }

    fn visit_block(&mut self, b: &HirBlock) {
        axle_hir::walk_hir_block(self, b);
    }

    fn visit_lambda(&mut self, l: &HirLambda) {
        self.collect_lambda_hints(l);
        // Still descend into the body so parameter-name hints on calls the
        // lambda makes are collected (the body is not reached by any other
        // walk — lambdas live on `HirProgram.lambdas`, not inline).
        axle_hir::walk_hir_lambda(self, l);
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
            if let Some(hint) = build_hint(s.span, decl, self.rope, self.source_map, self.hir) {
                self.hints.push(hint);
            }
        }
        axle_hir::walk_hir_stmt(self, s);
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
                _ => {}
            }
        }
        axle_hir::walk_hir_expr(self, e);
    }
}

impl<'a> Collector<'a> {
    /// Emit one `name:` hint per positional argument of a free-function
    /// or instance-method call. A `Method` call prepends the receiver into
    /// `args[0]` (the way sema builds it, mirroring the synthetic `self`
    /// at `params[0]`), so the user arguments start one slot later — the
    /// `arg_offset` skips that receiver while [`crate::render::param_names`]
    /// already drops `self`, keeping argument i aligned with parameter i.
    /// Constructor / trait / builtin / vector / lambda / import targets
    /// carry ambiguous indices or no single resolvable callee, so they are
    /// left alone. Names and arguments are zipped to the shorter of the
    /// two, so a partially typed call labels its present arguments without
    /// ever mislabelling a slot — name i maps to user-facing parameter i.
    fn collect_param_hints(&mut self, call: &HirCallExpr) {
        let arg_offset = match &call.target {
            HirCallTarget::Function(_) => 0,
            HirCallTarget::Method { .. } => 1,
            // Trait-method calls carry no `HirFunction` callee; param names
            // come from the trait contract via a dedicated helper.
            HirCallTarget::TraitMethod {
                trait_id,
                method_index,
            } => {
                self.collect_trait_method_param_hints(call, *trait_id, *method_index);
                return;
            }
            HirCallTarget::Builtin(_)
            | HirCallTarget::Constructor(_)
            | HirCallTarget::VectorBuiltin { .. }
            | HirCallTarget::Indirect(_)
            | HirCallTarget::Import(_) => return,
        };
        let Some(callee) = signature_help::resolve_callee(call, self.hir) else {
            return;
        };
        let names = render::param_names(self.hir, callee);
        let Some(user_args) = call.args.get(arg_offset..) else {
            return;
        };
        // Zip truncates to the shorter side, so an over- or under-typed
        // call labels only the slots it actually has — `add(1` against
        // `fn add(a, b)` still names `a:` instead of going blank.
        for (name, arg) in names.iter().zip(user_args) {
            if name.is_empty() || arg.span.source() != self.source {
                continue;
            }
            if let Some(hint) = self.param_hint(name, arg.span) {
                self.hints.push(hint);
            }
        }
    }

    /// Emit `name:` hints at a trait-method call's argument positions.
    /// The receiver occupies `args[0]` (sema prepends it), so user args
    /// start at index 1. Param names come from the [`HirTraitMethod`] contract.
    fn collect_trait_method_param_hints(
        &mut self,
        call: &HirCallExpr,
        trait_id: TypeId,
        method_index: u32,
    ) {
        let Some((_, def)) = self.hir.types.get(trait_id.0 as usize) else {
            return;
        };
        let HirTypeDef::Trait { methods, .. } = def else {
            return;
        };
        let Some(m) = methods.get(method_index as usize) else {
            return;
        };
        let names: Vec<String> = m
            .params
            .iter()
            .filter(|p| p.name != naming::SELF_PARAM_NAME)
            .map(|p| p.name.clone())
            .collect();
        // Receiver occupies args[0]; user args begin at 1.
        let user_args = call.args.get(1..).unwrap_or(&[]);
        for (name, arg) in names.iter().zip(user_args) {
            if name.is_empty() || arg.span.source() != self.source {
                continue;
            }
            if let Some(hint) = self.param_hint(name, arg.span) {
                self.hints.push(hint);
            }
        }
    }

    /// Emit a `: T` type hint on each lambda parameter whose type is
    /// inferred — no `: T` spelled in the `(params)` head. Every lambda
    /// parameter shares the lambda's span, so the head is read from the
    /// source: the parenthesised list is split on `,`, a segment carrying
    /// a `:` is taken as an explicit annotation and skipped, and the hint
    /// is anchored just past the parameter name (mirroring the inferred
    /// `let` rule so a `: T : T` can never double-print).
    fn collect_lambda_hints(&mut self, lambda: &HirLambda) {
        if lambda.span.source() != self.source
            || lambda.span.start() >= self.visible_end
            || lambda.span.end() <= self.visible_start
        {
            return;
        }
        let Some((region, region_start)) = lambda_param_region(self.rope, lambda.span.start())
        else {
            return;
        };
        // Walk the params and the comma-separated source segments in
        // lockstep; `zip` truncates if a malformed head desyncs the two,
        // so a stray segment never mislabels a parameter.
        let mut seg_start = 0usize;
        for (param, segment) in lambda.params.iter().zip(region.split(',')) {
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
        let Some(callee) = self.hir.functions.get(fid.0 as usize) else {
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
        let anchor = Span::with_source(self.source, anchor_byte, anchor_byte);
        let range_start = to_tower_range(self.source_map.span_to_lsp_range(anchor)?).start;
        let ty_str = render::render_type(self.hir, &param.ty);
        Some(InlayHint {
            position: Position {
                line: range_start.line,
                character: range_start.character,
            },
            label: InlayHintLabel::String(format!(": {}", ty_str)),
            kind: Some(InlayHintKind::TYPE),
            text_edits: None,
            tooltip: None,
            padding_left: None,
            padding_right: None,
            data: None,
        })
    }

    /// A zero-width `name:` hint anchored at the argument's start, padded
    /// on the right so it reads `name: value`. `None` when the argument
    /// span can't be mapped to an LSP position.
    fn param_hint(&self, name: &str, arg_span: Span) -> Option<InlayHint> {
        let start = arg_span.start();
        let anchor = Span::with_source(arg_span.source(), start, start);
        let range_start = to_tower_range(self.source_map.span_to_lsp_range(anchor)?).start;
        Some(InlayHint {
            position: Position {
                line: range_start.line,
                character: range_start.character,
            },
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
