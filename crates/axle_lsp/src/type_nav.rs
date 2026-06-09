//! `textDocument/typeDefinition` and `textDocument/implementation`.
//!
//! `typeDefinition` navigates from an expression to the declaration of
//! *its type* (`obj` → `class Obj`). `implementation` navigates from a
//! type under the cursor to every type that implements / extends it
//! (`interface I` → its implementors). Both read the declaration head
//! span via `HirProgram::type_def_span` and resolve cross-file URIs from
//! the span's source.

use crate::conversions::{position_to_offset, to_tower_range, uri_for_source};
use crate::document::Document;
use axle_hir::ids::TypeId;
use axle_hir::{HirCallTarget, HirExpr, HirExprKind, HirProgram, HirType, HirTypeDef};
use tower_lsp::lsp_types::{Location, Position, Url};

/// Navigate to the declaration of the cursor expression's type.
pub fn type_definition_at(doc: &Document, uri: &Url, position: Position) -> Option<Location> {
    let report = doc.report.as_ref()?;
    let analysis = report.analysis.as_ref()?;
    let offset = position_to_offset(&doc.rope, position)?;
    let node = analysis
        .span_index
        .smallest_enclosing(report.source_id, offset)?;
    let (expr, _) = crate::goto::find_expr_with_fn(&analysis.hir, node)?;
    let id = user_type_id(&expr.ty)?;
    let span = analysis.hir.type_def_span(id)?;
    Some(Location {
        uri: uri_for_source(&report.source_map, span.source()).unwrap_or_else(|| uri.clone()),
        range: to_tower_range(report.source_map.span_to_lsp_range(span)?),
    })
}

/// Navigate to every type that implements / extends the type under the
/// cursor.
pub fn implementation_at(doc: &Document, uri: &Url, position: Position) -> Option<Vec<Location>> {
    let report = doc.report.as_ref()?;
    let analysis = report.analysis.as_ref()?;
    let offset = position_to_offset(&doc.rope, position)?;
    let node = analysis
        .span_index
        .smallest_enclosing(report.source_id, offset)?;
    let (expr, _) = crate::goto::find_expr_with_fn(&analysis.hir, node)?;
    let target = named_type_id(&expr).or_else(|| user_type_id(&expr.ty))?;

    let out: Vec<Location> = implementors(&analysis.hir, target)
        .into_iter()
        .filter_map(|tid| {
            let span = analysis.hir.type_def_span(tid)?;
            Some(Location {
                uri: uri_for_source(&report.source_map, span.source())
                    .unwrap_or_else(|| uri.clone()),
                range: to_tower_range(report.source_map.span_to_lsp_range(span)?),
            })
        })
        .collect();
    Some(out)
}

/// Peel pointer / borrow / nullable / container wrappers down to the
/// underlying user `TypeId`, if any.
fn user_type_id(ty: &HirType) -> Option<TypeId> {
    match ty {
        HirType::User(id) => Some(*id),
        HirType::HeapOwned(inner)
        | HirType::HeapShared(inner)
        | HirType::HeapWeak(inner)
        | HirType::Borrow(inner)
        | HirType::Nullable(inner)
        | HirType::Future(inner)
        | HirType::AsyncFuture(inner)
        | HirType::Range(inner) => user_type_id(inner),
        HirType::ArenaRef(inner, _) => user_type_id(inner),
        _ => None,
    }
}

/// The type an expression *names* (as opposed to the type it evaluates
/// to): a struct literal's type, a scoped path's namespace, a cast /
/// type-check target, or a constructor call's class.
fn named_type_id(expr: &HirExpr) -> Option<TypeId> {
    match &expr.kind {
        HirExprKind::StructInit(s) => Some(s.ty),
        HirExprKind::ScopedPath { namespace, .. } => Some(*namespace),
        HirExprKind::TypeCheck(tc) => Some(tc.against),
        HirExprKind::Cast(c) => user_type_id(&c.to),
        HirExprKind::Call(call) => match &call.target {
            HirCallTarget::Constructor(id) => Some(*id),
            _ => None,
        },
        _ => None,
    }
}

/// Every type that implements / extends `target`: a class with `target`
/// as its base or in its interface list, or an interface that extends it.
fn implementors(hir: &HirProgram, target: TypeId) -> Vec<TypeId> {
    let mut out = Vec::new();
    for (tid, def) in &hir.types {
        let hit = match def {
            HirTypeDef::Class {
                base, interfaces, ..
            } => *base == Some(target) || interfaces.contains(&target),
            HirTypeDef::Interface { extends, .. } => extends.contains(&target),
            HirTypeDef::Struct { .. } | HirTypeDef::Enum { .. } | HirTypeDef::Alias { .. } => false,
        };
        if hit {
            out.push(*tid);
        }
    }
    out
}
