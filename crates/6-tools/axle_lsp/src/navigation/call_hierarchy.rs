//! `textDocument/prepareCallHierarchy` + `callHierarchy/{incoming,outgoing}Calls`.
//!
//! The call graph is read straight off the project-unit `HirProgram`:
//! a `Call` resolves to a referenceable `FunctionId`
//! ([`HirCallTarget::referenceable_function_id`]) and carries the
//! identifier span ([`axle_hir::expr::HirCallExpr::callee_span`]) sema already
//! stamped — the LSP only reads them.
//!
//! - *prepare* resolves the cursor to a function (the call under it, or
//!   the function enclosing it) and returns one [`CallHierarchyItem`]
//!   whose `data` stashes the `FunctionId` for the follow-up requests.
//! - *incoming* finds every non-synthetic function whose body calls the
//!   target.
//! - *outgoing* finds every function the target's body calls.
//!
//! Compiler-synthesised functions (ctor / dtor) are filtered from the
//! results via [`axle_hir_core::naming::is_synthetic_function`] so the
//! hierarchy shows only user-meaningful edges.

use tower_lsp::lsp_types::{
    CallHierarchyIncomingCall, CallHierarchyItem, CallHierarchyOutgoingCall, Position, Range,
    SymbolKind, Url,
};

use axle_diagnostics::{SourceId, Span};
use axle_hir_core::ids::FunctionId;
use axle_hir_core::naming;

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::HirFunction;
use axle_hir::visitor::{walk_hir_expr, walk_hir_function, HirVisit};

use super::references::{classify_cursor, RefTarget};
use super::unit_view::UnitView;
use crate::session::analysis::Analysis;
use crate::session::conversions::{position_to_offset, to_tower_range};
use crate::session::document::Document;

/// Resolve the cursor to a single call-hierarchy root. `uri` is the
/// active document, used as the item URI when the function's own source
/// path can't be turned into a file URI (e.g. an unsaved buffer).
pub fn prepare(doc: &Document, uri: &Url, position: Position) -> Option<Vec<CallHierarchyItem>> {
    let report = doc.report.as_ref()?;
    let analysis = report.analysis.as_ref()?;
    let unit = UnitView::of_report(report)?;
    let offset = position_to_offset(&doc.rope, position)?;
    let f = analysis.cursor_function(report.source_id, offset)?;
    let item = unit.function_item(f, uri)?;
    Some(vec![item])
}

/// Functions that call the item's function, each with the call sites.
pub fn incoming(doc: &Document, item: &CallHierarchyItem) -> Vec<CallHierarchyIncomingCall> {
    let Some(unit) = UnitView::of_document(doc) else {
        return Vec::new();
    };
    let Some(target) = fid_of_item(item) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for caller in &unit.hir.functions {
        if naming::is_synthetic_function(&caller.name) {
            continue;
        }
        let from_ranges: Vec<Range> = CallCollector::within(caller)
            .into_iter()
            .filter(|(fid, _)| *fid == target)
            .filter_map(|(_, span)| Some(to_tower_range(unit.source_map.span_to_lsp_range(span)?)))
            .collect();
        if from_ranges.is_empty() {
            continue;
        }
        if let Some(from) = unit.function_item(caller, &item.uri) {
            out.push(CallHierarchyIncomingCall { from, from_ranges });
        }
    }
    out
}

/// Functions the item's function calls, each with the call sites inside it.
pub fn outgoing(doc: &Document, item: &CallHierarchyItem) -> Vec<CallHierarchyOutgoingCall> {
    let Some(unit) = UnitView::of_document(doc) else {
        return Vec::new();
    };
    let target = fid_of_item(item).and_then(|id| unit.hir.functions.get(id.0 as usize));
    let Some(f) = target else {
        return Vec::new();
    };
    // Group call sites by callee, preserving first-seen order.
    let mut by_callee: Vec<(FunctionId, Vec<Range>)> = Vec::new();
    for (callee, span) in CallCollector::within(f) {
        let Some(range) = unit.source_map.span_to_lsp_range(span).map(to_tower_range) else {
            continue;
        };
        match by_callee.iter_mut().find(|(c, _)| *c == callee) {
            Some(entry) => entry.1.push(range),
            None => by_callee.push((callee, vec![range])),
        }
    }
    by_callee
        .into_iter()
        .filter_map(|(callee, from_ranges)| {
            let cf = unit.hir.functions.get(callee.0 as usize)?;
            if naming::is_synthetic_function(&cf.name) {
                return None;
            }
            Some(CallHierarchyOutgoingCall {
                to: unit.function_item(cf, &item.uri)?,
                from_ranges,
            })
        })
        .collect()
}

impl Analysis {
    /// The function the cursor names: the callee of a `Call` under it, else
    /// the narrowest user function whose extent encloses the offset.
    fn cursor_function(&self, source: SourceId, offset: u32) -> Option<&HirFunction> {
        if let Some(node) = self.span_index.smallest_enclosing(source, offset) {
            if let Some(RefTarget::Function(fid)) = classify_cursor(&self.hir, node) {
                return self.hir.functions.get(fid.0 as usize);
            }
        }
        self.hir.user_function_at(source, offset)
    }
}

impl UnitView<'_> {
    fn function_item(&self, f: &HirFunction, fallback: &Url) -> Option<CallHierarchyItem> {
        // The function's own file URI; for an unsaved buffer whose path
        // isn't an absolute file path, fall back to the request's document.
        let location = self.location_of(f.span, fallback)?;
        Some(CallHierarchyItem {
            name: f.name.clone(),
            kind: SymbolKind::FUNCTION,
            tags: None,
            detail: None,
            uri: location.uri,
            range: location.range,
            // No separate name span on `HirFunction`; the header range
            // doubles as the selection range.
            selection_range: location.range,
            data: Some(serde_json::json!(f.id.0)),
        })
    }
}

/// Recover the `FunctionId` stashed in [`UnitView::function_item`]'s `data`.
fn fid_of_item(item: &CallHierarchyItem) -> Option<FunctionId> {
    let raw: u32 = item
        .data
        .as_ref()
        .and_then(|v| serde_json::from_value(v.clone()).ok())?;
    Some(FunctionId(raw))
}

struct CallCollector {
    calls: Vec<(FunctionId, Span)>,
}

impl CallCollector {
    /// Every `(callee, callee_span)` referenceable call inside `f`'s body.
    fn within(f: &HirFunction) -> Vec<(FunctionId, Span)> {
        let mut collector = Self { calls: Vec::new() };
        walk_hir_function(&mut collector, f);
        collector.calls
    }
}

impl HirVisit for CallCollector {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Call(call) = &expr.kind {
            if let Some(fid) = call.target.referenceable_function_id() {
                self.calls.push((fid, call.callee_span));
            }
        }
        walk_hir_expr(self, expr);
    }
}
