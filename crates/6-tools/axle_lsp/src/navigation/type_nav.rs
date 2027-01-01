//! `textDocument/typeDefinition` and `textDocument/implementation`.
//!
//! `typeDefinition` navigates from an expression to the declaration of
//! *its type* (`obj` → `class Obj`). `implementation` navigates from a
//! type under the cursor to every declared type that lists it after `:` or extends it
//! (`trait I` → its classes, structs and enums). Both read the declaration head
//! span via `HirProgram::type_def_span` and resolve cross-file URIs from
//! the span's source.

use tower_lsp::lsp_types::{Location, Position, Url};

use axle_hir_core::ids::TypeId;

use axle_hir::program::{HirProgram, HirTypeDef};

use super::goto;
use super::unit_view::UnitView;
use crate::session::conversions::position_to_offset;
use crate::session::document::Document;

/// Navigate to the declaration of the cursor expression's type.
pub fn type_definition_at(doc: &Document, uri: &Url, position: Position) -> Option<Location> {
    let report = doc.report.as_ref()?;
    let analysis = report.analysis.as_ref()?;
    let unit = UnitView::of_report(report)?;
    let offset = position_to_offset(&doc.rope, position)?;
    let node = analysis
        .span_index
        .smallest_enclosing(report.source_id, offset)?;
    let (expr, _) = goto::find_expr_with_fn(unit.hir, node)?;
    let id = expr.ty.peel_class_id_through_future()?;
    let span = unit.hir.type_def_span(id)?;
    unit.location_of(span, uri)
}

/// Navigate to every type that lists it after `:` or extends the type under the
/// cursor.
pub fn implementation_at(doc: &Document, uri: &Url, position: Position) -> Option<Vec<Location>> {
    let report = doc.report.as_ref()?;
    let analysis = report.analysis.as_ref()?;
    let unit = UnitView::of_report(report)?;
    let offset = position_to_offset(&doc.rope, position)?;
    let node = analysis
        .span_index
        .smallest_enclosing(report.source_id, offset)?;
    let (expr, _) = goto::find_expr_with_fn(unit.hir, node)?;
    let target = expr
        .named_type_id()
        .or_else(|| expr.ty.peel_class_id_through_future())?;

    let out: Vec<Location> = declarers(unit.hir, target)
        .into_iter()
        .filter_map(|tid| unit.location_of(unit.hir.type_def_span(tid)?, uri))
        .collect();
    Some(out)
}

/// Every declared type that lists `target` after `:` or extends it: a class with
/// `target` as its base or in its trait list, a struct or enum naming it in its
/// header, or a trait that extends it.
///
/// An instantiated generic is a record the compiler made from its template, so
/// it is not listed: the template already answers, and the instance would
/// repeat the template's declaration site as a second location (and a second
/// count on the code lens).
pub fn declarers(hir: &HirProgram, target: TypeId) -> Vec<TypeId> {
    hir.types
        .iter()
        .filter(|(_, def)| def.instantiated_from().is_none())
        .filter(|(_, def)| named_in_header(def).contains(&target))
        .map(|(tid, _)| *tid)
        .collect()
}

/// The types `def` names as its base, a trait it declares, or a trait it extends,
/// each once.
pub(super) fn named_in_header(def: &HirTypeDef) -> Vec<TypeId> {
    let (base, traits): (Option<TypeId>, &[TypeId]) = match def {
        HirTypeDef::Class { base, traits, .. } | HirTypeDef::Exception { base, traits, .. } => {
            (*base, traits)
        }
        HirTypeDef::Trait { extends, .. } => (None, extends),
        HirTypeDef::Struct { traits, .. } | HirTypeDef::Enum { traits, .. } => (None, traits),
        HirTypeDef::Alias { .. } => (None, &[]),
    };
    let mut named: Vec<TypeId> = base.into_iter().collect();
    for id in traits {
        if !named.contains(id) {
            named.push(*id);
        }
    }
    named
}
