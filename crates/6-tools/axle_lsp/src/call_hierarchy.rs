//! `textDocument/prepareCallHierarchy` + `callHierarchy/{incoming,outgoing}Calls`.
//!
//! The call graph is read straight off the project-unit `HirProgram`:
//! a `Call` resolves to a referenceable `FunctionId`
//! ([`HirCallTarget::referenceable_function_id`]) and carries the
//! identifier span ([`axle_hir::HirCallExpr::callee_span`]) sema already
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
//! results via [`axle_hir::naming::is_synthetic_function`] so the
//! hierarchy shows only user-meaningful edges.

use tower_lsp::lsp_types::{
    CallHierarchyIncomingCall, CallHierarchyItem, CallHierarchyOutgoingCall, Position, Range,
    SymbolKind, Url,
};

use axle_diagnostics::{SourceId, SourceMap, Span};
use axle_hir::span_index::SpanIndex;
use axle_hir::{
    naming, walk_hir_expr, walk_hir_function, FunctionId, HirExpr, HirExprKind, HirFunction,
    HirProgram, HirVisit,
};

use crate::conversions::{position_to_offset, to_tower_range, uri_for_source};
use crate::document::Document;
use crate::references::{classify_cursor, RefTarget};

/// Resolve the cursor to a single call-hierarchy root. `uri` is the
/// active document, used as the item URI when the function's own source
/// path can't be turned into a file URI (e.g. an unsaved buffer).
pub fn prepare(doc: &Document, uri: &Url, position: Position) -> Option<Vec<CallHierarchyItem>> {
    let report = doc.report.as_ref()?;
    let analysis = report.analysis.as_ref()?;
    let offset = position_to_offset(&doc.rope, position)?;
    let f = resolve_function(
        &analysis.hir,
        &analysis.span_index,
        report.source_id,
        offset,
    )?;
    let item = item_for(&report.source_map, f, uri)?;
    Some(vec![item])
}

/// Functions that call the item's function, each with the call sites.
pub fn incoming(doc: &Document, item: &CallHierarchyItem) -> Vec<CallHierarchyIncomingCall> {
    let Some((hir, source_map)) = unit(doc) else {
        return Vec::new();
    };
    let Some(target) = fid_of_item(item) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for caller in &hir.functions {
        if naming::is_synthetic_function(&caller.name) {
            continue;
        }
        let from_ranges: Vec<Range> = calls_in(caller)
            .into_iter()
            .filter(|(fid, _)| *fid == target)
            .filter_map(|(_, span)| Some(to_tower_range(source_map.span_to_lsp_range(span)?)))
            .collect();
        if from_ranges.is_empty() {
            continue;
        }
        if let Some(from) = item_for(source_map, caller, &item.uri) {
            out.push(CallHierarchyIncomingCall { from, from_ranges });
        }
    }
    out
}

/// Functions the item's function calls, each with the call sites inside it.
pub fn outgoing(doc: &Document, item: &CallHierarchyItem) -> Vec<CallHierarchyOutgoingCall> {
    let Some((hir, source_map)) = unit(doc) else {
        return Vec::new();
    };
    let target = fid_of_item(item).and_then(|id| hir.functions.get(id.0 as usize));
    let Some(f) = target else {
        return Vec::new();
    };
    // Group call sites by callee, preserving first-seen order.
    let mut by_callee: Vec<(FunctionId, Vec<Range>)> = Vec::new();
    for (callee, span) in calls_in(f) {
        let Some(range) = source_map.span_to_lsp_range(span).map(to_tower_range) else {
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
            let cf = hir.functions.get(callee.0 as usize)?;
            if naming::is_synthetic_function(&cf.name) {
                return None;
            }
            Some(CallHierarchyOutgoingCall {
                to: item_for(source_map, cf, &item.uri)?,
                from_ranges,
            })
        })
        .collect()
}

fn unit(doc: &Document) -> Option<(&HirProgram, &SourceMap)> {
    let report = doc.report.as_ref()?;
    let analysis = report.analysis.as_ref()?;
    Some((&analysis.hir, &report.source_map))
}

/// The function the cursor names: the callee of a `Call` under it, else
/// the smallest function whose span encloses the offset.
fn resolve_function<'a>(
    hir: &'a HirProgram,
    span_index: &SpanIndex,
    source: SourceId,
    offset: u32,
) -> Option<&'a HirFunction> {
    if let Some(node) = span_index.smallest_enclosing(source, offset) {
        if let Some(RefTarget::Function(fid)) = classify_cursor(hir, node) {
            return hir.functions.get(fid.0 as usize);
        }
    }
    hir.functions
        .iter()
        .filter(|f| f.span.source() == source)
        .filter(|f| f.span.start() <= offset && offset <= f.span.end())
        .min_by_key(|f| f.span.end().saturating_sub(f.span.start()))
}

fn item_for(source_map: &SourceMap, f: &HirFunction, fallback: &Url) -> Option<CallHierarchyItem> {
    // The function's own file URI; for an unsaved buffer whose path
    // isn't an absolute file path, fall back to the request's document.
    let uri: Url = uri_for_source(source_map, f.span.source()).unwrap_or_else(|| fallback.clone());
    let range = to_tower_range(source_map.span_to_lsp_range(f.span)?);
    Some(CallHierarchyItem {
        name: f.name.clone(),
        kind: SymbolKind::FUNCTION,
        tags: None,
        detail: None,
        uri,
        range,
        // No separate name span on `HirFunction`; the header range
        // doubles as the selection range.
        selection_range: range,
        data: Some(serde_json::json!(f.id.0)),
    })
}

/// Recover the `FunctionId` stashed in [`item_for`]'s `data`.
fn fid_of_item(item: &CallHierarchyItem) -> Option<FunctionId> {
    let raw: u32 = item
        .data
        .as_ref()
        .and_then(|v| serde_json::from_value(v.clone()).ok())?;
    Some(FunctionId(raw))
}

/// Every `(callee, callee_span)` referenceable call inside `f`'s body.
fn calls_in(f: &HirFunction) -> Vec<(FunctionId, Span)> {
    let mut c = CallCollector { calls: Vec::new() };
    walk_hir_function(&mut c, f);
    c.calls
}

struct CallCollector {
    calls: Vec<(FunctionId, Span)>,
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
