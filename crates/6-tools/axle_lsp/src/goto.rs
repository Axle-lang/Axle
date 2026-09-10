//! `textDocument/definition` handler.
//!
//! Cursor → [`HirNodeId`] via [`SpanIndex`] → the expression at that
//! node → the span of whatever the expression refers to. Each arm
//! below covers one `HirExprKind` that can reasonably be "navigated
//! to". Unsupported variants return `None` (LSP convention).

use tower_lsp::lsp_types::{Location, Position, Url};

use axle_diagnostics::Span;
use axle_hir::ids::TypeId;
use axle_hir::HirType;
use axle_hir::{
    walk_hir_expr, walk_hir_program, HirCallTarget, HirExpr, HirExprKind, HirFunction, HirNodeId,
    HirProgram, HirTypeDef, HirVisit, LocalId, ParamId,
};

use crate::conversions::{self, position_to_offset};
use crate::document::Document;

/// Compute a single `Location` that the cursor at `position` resolves to.
pub fn definition_at(doc: &Document, uri: &Url, position: Position) -> Option<Location> {
    let report = doc.report.as_ref()?;
    // Fall back to the last clean analysis while the file is mid-edit (no
    // current HIR on a parse error), mirroring `hover::hover_at` — otherwise
    // ctrl+click dies on the first transient error.
    let analysis = report
        .analysis
        .as_ref()
        .or(doc.last_good_analysis.as_ref())?;
    let offset = position_to_offset(&doc.rope, position)?;
    let node = analysis
        .span_index
        .smallest_enclosing(report.source_id, offset)?;
    let (expr, enclosing) = find_expr_with_fn(&analysis.hir, node)?;
    let span = resolve_definition_span(&expr, enclosing, &analysis.hir)?;
    let range = conversions::to_tower_range(report.source_map.span_to_lsp_range(span)?);
    // The target may live in another project file; resolve its URI from
    // the span's source, falling back to the current document.
    let target_uri = conversions::uri_for_source(&report.source_map, span.source())
        .unwrap_or_else(|| uri.clone());
    Some(Location {
        uri: target_uri,
        range,
    })
}

fn resolve_definition_span(
    expr: &HirExpr,
    enclosing: Option<&HirFunction>,
    hir: &HirProgram,
) -> Option<Span> {
    use HirExprKind::*;
    match &expr.kind {
        Local(id) => enclosing.and_then(|f| local_span(f, *id)),
        Param(id) => enclosing.and_then(|f| param_span(f, *id)),
        Call(call) => call_target_span(&call.target, hir),
        Field(f) => field_span(f.origin, f.index, hir),
        StructInit(s) => type_span(s.ty, hir),
        ScopedPath { namespace, .. } => type_span(*namespace, hir),
        Cast(c) => type_head_span(&c.to, hir),
        TypeCheck(tc) => type_span(tc.against, hir),
        // Nothing meaningful to navigate to for literals, operators,
        // control flow, allocations, etc.
        _ => None,
    }
}

fn local_span(f: &HirFunction, id: LocalId) -> Option<Span> {
    f.locals.iter().find(|l| l.id == id).map(|l| l.span)
}

fn param_span(f: &HirFunction, id: ParamId) -> Option<Span> {
    f.params.iter().find(|p| p.id == id).map(|p| p.span)
}

fn call_target_span(target: &HirCallTarget, hir: &HirProgram) -> Option<Span> {
    use HirCallTarget::*;
    match target {
        Function(id) => hir.functions.get(id.0 as usize).map(|f| f.span),
        Method { class, .. } => type_span(*class, hir),
        TraitMethod {
            trait_id,
            method_index,
        } => {
            // Navigate to the specific method contract span when available;
            // fall back to the trait head so goto always lands somewhere.
            hir.types
                .get(trait_id.0 as usize)
                .and_then(|(_, def)| match def {
                    HirTypeDef::Trait { methods, .. } => {
                        methods.get(*method_index as usize).map(|m| m.span)
                    }
                    _ => None,
                })
                .or_else(|| type_span(*trait_id, hir))
        }
        Constructor(id) => type_span(*id, hir),
        Builtin(_) | VectorBuiltin { .. } | Indirect(_) | Import(_) => None,
    }
}

fn field_span(class: TypeId, index: u32, hir: &HirProgram) -> Option<Span> {
    let (_, def) = hir.types.get(class.0 as usize)?;
    let fields = match def {
        HirTypeDef::Struct { fields, .. }
        | HirTypeDef::Class { fields, .. }
        | HirTypeDef::Exception { fields, .. } => fields,
        HirTypeDef::Trait { .. } | HirTypeDef::Enum { .. } | HirTypeDef::Alias { .. } => {
            return None;
        }
    };
    fields.get(index as usize).map(|f| f.span)
}

fn type_span(id: TypeId, hir: &HirProgram) -> Option<Span> {
    // The declaration head span is stamped on the `HirTypeDef` by sema,
    // so navigation lands on the `class Foo` / `struct Bar` line rather
    // than the first member.
    hir.type_def_span(id)
}

fn type_head_span(ty: &axle_hir::HirType, hir: &HirProgram) -> Option<Span> {
    match ty {
        HirType::User(id) => type_span(*id, hir),
        _ => None,
    }
}

/// Locate the `HirExpr` matching `target` and the function that
/// encloses it (if any). Returning both lets callers resolve `Local`
/// and `Param` references against their declaring function.
pub(crate) fn find_expr_with_fn(
    hir: &HirProgram,
    target: HirNodeId,
) -> Option<(HirExpr, Option<&HirFunction>)> {
    let mut v = Finder {
        target,
        found: None,
        fn_of_match: None,
        current_fn: None,
    };
    walk_hir_program(&mut v, hir);
    let found = v.found?;
    let enclosing = v
        .fn_of_match
        .and_then(|fid| hir.functions.get(fid.0 as usize));
    Some((found, enclosing))
}

struct Finder {
    target: HirNodeId,
    found: Option<HirExpr>,
    fn_of_match: Option<axle_hir::FunctionId>,
    current_fn: Option<axle_hir::FunctionId>,
}

impl HirVisit for Finder {
    fn visit_function(&mut self, f: &HirFunction) {
        let prev = self.current_fn.replace(f.id);
        axle_hir::walk_hir_function(self, f);
        self.current_fn = prev;
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        if self.found.is_some() {
            return;
        }
        if expr.id == self.target {
            self.found = Some(expr.clone());
            self.fn_of_match = self.current_fn;
            return;
        }
        walk_hir_expr(self, expr);
    }
}
