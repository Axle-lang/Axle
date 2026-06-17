//! `textDocument/references` handler.
//!
//! Resolve the cursor to a definition kind (local / param / top-level
//! function) and walk the HIR to collect every expression that refers
//! to the same definition.
//!
//! O(n) per request. A real `ReferenceIndex` would cut this to
//! O(1) + O(uses) but requires the salsa phase; this implementation
//! is a full walk.

use crate::conversions::{position_to_offset, to_tower_range};
use crate::document::Document;
use axle_diagnostics::{SourceMap, Span};
use axle_hir::{
    walk_hir_expr, walk_hir_program, FunctionId, HirCallTarget, HirExpr, HirExprKind, HirFunction,
    HirNodeId, HirProgram, HirVisit, LocalId, ParamId,
};
use tower_lsp::lsp_types::{Location, Position, Url};

/// What a cursor resolves to. Only variants we can cross-reference
/// are tracked — opaque call targets (builtin, import, lambda)
/// aren't navigable as references in this pass.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefTarget {
    Local { fn_id: FunctionId, local: LocalId },
    Param { fn_id: FunctionId, param: ParamId },
    Function(FunctionId),
}

pub fn references_at(
    doc: &Document,
    uri: &Url,
    position: Position,
    include_declaration: bool,
) -> Option<Vec<Location>> {
    let report = doc.report.as_ref()?;
    let analysis = report.analysis.as_ref()?;
    let offset = position_to_offset(&doc.rope, position)?;
    let node = analysis
        .span_index
        .smallest_enclosing(report.source_id, offset)?;
    let target = classify_cursor(&analysis.hir, node)?;
    let spans = collect_reference_spans(&analysis.hir, target, include_declaration);
    let locations = spans
        .into_iter()
        .filter_map(|span| {
            Some(Location {
                // A reference may sit in another project file.
                uri: crate::conversions::uri_for_source(&report.source_map, span.source())
                    .unwrap_or_else(|| uri.clone()),
                range: to_tower_range(report.source_map.span_to_lsp_range(span)?),
            })
        })
        .collect();
    Some(locations)
}

/// Classify the HIR expression at `node` into a navigable target.
/// Used by references + rename.
pub fn classify_cursor(hir: &HirProgram, node: HirNodeId) -> Option<RefTarget> {
    let mut f = CursorClassifier {
        target: node,
        result: None,
        current_fn: None,
    };
    walk_hir_program(&mut f, hir);
    f.result
}

struct CursorClassifier {
    target: HirNodeId,
    result: Option<RefTarget>,
    current_fn: Option<FunctionId>,
}

impl HirVisit for CursorClassifier {
    fn visit_function(&mut self, f: &HirFunction) {
        let prev = self.current_fn.replace(f.id);
        axle_hir::walk_hir_function(self, f);
        self.current_fn = prev;
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        if self.result.is_some() {
            return;
        }
        if expr.id == self.target {
            self.result = match &expr.kind {
                HirExprKind::Local(local) => self.current_fn.map(|fn_id| RefTarget::Local {
                    fn_id,
                    local: *local,
                }),
                HirExprKind::Param(param) => self.current_fn.map(|fn_id| RefTarget::Param {
                    fn_id,
                    param: *param,
                }),
                HirExprKind::Call(call) => match call.target {
                    HirCallTarget::Function(fid) => Some(RefTarget::Function(fid)),
                    HirCallTarget::Method { .. }
                    | HirCallTarget::InterfaceMethod { .. }
                    | HirCallTarget::Builtin(_)
                    | HirCallTarget::VectorBuiltin { .. }
                    | HirCallTarget::Constructor(_)
                    | HirCallTarget::Lambda(_)
                    | HirCallTarget::Import(_) => None,
                },
                _ => None,
            };
            return;
        }
        walk_hir_expr(self, expr);
    }
}

/// Return every span that references `target`. `include_declaration`
/// prepends the definition span when `true`.
pub fn collect_reference_spans(
    hir: &HirProgram,
    target: RefTarget,
    include_declaration: bool,
) -> Vec<Span> {
    let mut collector = Collector {
        target,
        spans: Vec::new(),
        current_fn: None,
    };
    walk_hir_program(&mut collector, hir);
    if include_declaration {
        if let Some(decl) = declaration_span(hir, target) {
            collector.spans.insert(0, decl);
        }
    }
    collector.spans
}

/// Span of the binding / definition that `target` refers to: the `let`
/// / `const` / parameter binding for a local/param, or the function
/// header for a function. `None` when the id is out of range.
pub fn declaration_span(hir: &HirProgram, target: RefTarget) -> Option<Span> {
    match target {
        RefTarget::Local { fn_id, local } => {
            let f = hir.functions.get(fn_id.0 as usize)?;
            f.locals.iter().find(|l| l.id == local).map(|l| l.span)
        }
        RefTarget::Param { fn_id, param } => {
            let f = hir.functions.get(fn_id.0 as usize)?;
            f.params.iter().find(|p| p.id == param).map(|p| p.span)
        }
        RefTarget::Function(fid) => hir.functions.get(fid.0 as usize).map(|f| f.span),
    }
}

struct Collector {
    target: RefTarget,
    spans: Vec<Span>,
    current_fn: Option<FunctionId>,
}

impl HirVisit for Collector {
    fn visit_function(&mut self, f: &HirFunction) {
        let prev = self.current_fn.replace(f.id);
        axle_hir::walk_hir_function(self, f);
        self.current_fn = prev;
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        match (&self.target, &expr.kind) {
            (RefTarget::Local { fn_id, local }, HirExprKind::Local(lid))
                if self.current_fn == Some(*fn_id) && lid == local =>
            {
                self.spans.push(expr.span);
            }
            (RefTarget::Param { fn_id, param }, HirExprKind::Param(pid))
                if self.current_fn == Some(*fn_id) && pid == param =>
            {
                self.spans.push(expr.span);
            }
            (RefTarget::Function(fid), HirExprKind::Call(call)) => {
                if matches!(call.target, HirCallTarget::Function(cid) if cid == *fid) {
                    self.spans.push(expr.span);
                }
            }
            _ => {}
        }
        walk_hir_expr(self, expr);
    }
}

/// Helper used by rename — materialise the Locations for a target.
pub fn locations_for(
    hir: &HirProgram,
    source_map: &SourceMap,
    uri: &Url,
    target: RefTarget,
    include_declaration: bool,
) -> Vec<Location> {
    collect_reference_spans(hir, target, include_declaration)
        .into_iter()
        .filter_map(|span| {
            Some(Location {
                uri: uri.clone(),
                range: to_tower_range(source_map.span_to_lsp_range(span)?),
            })
        })
        .collect()
}
