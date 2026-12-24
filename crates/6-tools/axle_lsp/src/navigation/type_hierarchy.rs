//! `textDocument/prepareTypeHierarchy` + `typeHierarchy/{supertypes,subtypes}`.
//!
//! The type graph is read straight off the project-unit `HirProgram`:
//! - *prepare* resolves the cursor to a `TypeId` (the type a value has,
//!   the type a name refers to, or the declaration head under the cursor)
//!   and returns one [`TypeHierarchyItem`] whose `data` stashes the
//!   `TypeId` for the follow-ups.
//! - *supertypes* reads a class's base + traits, or a trait's
//!   parents.
//! - *subtypes* reuses [`super::type_nav::declarers`] — the same
//!   relation `textDocument/implementation` surfaces.
//!
//! Stdlib / synthesised types (no source span) are skipped, so the
//! hierarchy shows only navigable, user-meaningful nodes.

use tower_lsp::lsp_types::{Position, TypeHierarchyItem, Url};

use axle_hir_core::ids::TypeId;

use axle_hir::program::{HirProgram, HirTypeDef};

use super::unit_view::UnitView;
use super::{goto, type_nav};
use crate::hover::render;
use crate::outline::symbol_kind;
use crate::session::analysis::AnalysisReport;
use crate::session::conversions::position_to_offset;
use crate::session::document::Document;

/// Resolve the cursor to the single type-hierarchy root.
pub fn prepare(doc: &Document, uri: &Url, position: Position) -> Option<Vec<TypeHierarchyItem>> {
    let report = doc.report.as_ref()?;
    let unit = UnitView::of_report(report)?;
    let offset = position_to_offset(&doc.rope, position)?;
    let tid = report.type_at_offset(offset)?;
    let item = unit.type_item(tid, uri)?;
    Some(vec![item])
}

/// The direct supertypes of the item's type: a class's base class and
/// implemented traits, or a trait's parent traits.
pub fn supertypes(doc: &Document, item: &TypeHierarchyItem) -> Vec<TypeHierarchyItem> {
    doc.type_relatives(item, |hir, tid| match hir.try_type_def(tid) {
        Some(
            HirTypeDef::Class { base, traits, .. } | HirTypeDef::Exception { base, traits, .. },
        ) => base.iter().copied().chain(traits.iter().copied()).collect(),
        Some(HirTypeDef::Trait { extends, .. }) => extends.clone(),
        _ => Vec::new(),
    })
}

/// The direct subtypes of the item's type — every class/trait that
/// extends or declares it.
pub fn subtypes(doc: &Document, item: &TypeHierarchyItem) -> Vec<TypeHierarchyItem> {
    doc.type_relatives(item, type_nav::declarers)
}

impl Document {
    /// Decode the item's `TypeId`, compute related ids via `related`, and
    /// materialise each into a navigable item.
    fn type_relatives(
        &self,
        item: &TypeHierarchyItem,
        related: impl Fn(&HirProgram, TypeId) -> Vec<TypeId>,
    ) -> Vec<TypeHierarchyItem> {
        let Some(unit) = UnitView::of_document(self) else {
            return Vec::new();
        };
        let Some(tid) = tid_of_item(item) else {
            return Vec::new();
        };
        related(unit.hir, tid)
            .into_iter()
            .filter_map(|t| unit.type_item(t, &item.uri))
            .collect()
    }
}

impl AnalysisReport {
    /// The type the cursor names: the type a value evaluates to, the type a
    /// name refers to, or the declaration head the cursor sits in.
    fn type_at_offset(&self, offset: u32) -> Option<TypeId> {
        self.type_of_expression_at(offset)
            .or_else(|| self.type_declared_at(offset))
    }

    fn type_of_expression_at(&self, offset: u32) -> Option<TypeId> {
        let analysis = self.analysis.as_ref()?;
        let node = analysis
            .span_index
            .smallest_enclosing(self.source_id, offset)?;
        let (expr, _) = goto::find_expr_with_fn(&analysis.hir, node)?;
        expr.named_type_id()
            .or_else(|| expr.ty.peel_class_id_through_future())
    }

    /// The type whose name in its own head (`class Foo`) is under `offset`.
    fn type_declared_at(&self, offset: u32) -> Option<TypeId> {
        let unit = UnitView::of_report(self)?;
        unit.hir
            .types_written_in(self.source_id)
            .map(|(id, _)| id)
            .find(|id| {
                let name = unit.type_name_span(*id);
                name.is_some_and(|name| name.start() <= offset && offset <= name.end())
            })
    }
}

impl UnitView<'_> {
    /// A navigable item for `tid`. `None` for a type this project does not write,
    /// and for an alias, which is a second name of another type.
    fn type_item(&self, tid: TypeId, fallback: &Url) -> Option<TypeHierarchyItem> {
        let span = self.hir.type_def_span(tid)?;
        if !span.is_source() || span.source().is_anonymous() {
            return None;
        }
        let kind = symbol_kind::of_type(self.hir.try_type_def(tid)?)?;
        let location = self.location_of(span, fallback)?;
        Some(TypeHierarchyItem {
            name: render::type_name(self.hir, tid)?,
            kind,
            tags: None,
            detail: None,
            uri: location.uri,
            range: location.range,
            selection_range: location.range,
            data: Some(serde_json::json!(tid.0)),
        })
    }
}

/// Recover the `TypeId` stashed in [`UnitView::type_item`]'s `data`.
fn tid_of_item(item: &TypeHierarchyItem) -> Option<TypeId> {
    let raw: u32 = item
        .data
        .as_ref()
        .and_then(|v| serde_json::from_value(v.clone()).ok())?;
    Some(TypeId::new(raw))
}
