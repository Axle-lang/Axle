//! `textDocument/prepareTypeHierarchy` + `typeHierarchy/{supertypes,subtypes}`.
//!
//! The type graph is read straight off the project-unit `HirProgram`:
//! - *prepare* resolves the cursor to a `TypeId` (the type a value has,
//!   the type a name refers to, or the declaration head under the cursor)
//!   and returns one [`TypeHierarchyItem`] whose `data` stashes the
//!   `TypeId` for the follow-ups.
//! - *supertypes* reads a class's base + traits, or an trait's
//!   parents.
//! - *subtypes* reuses [`super::type_nav::implementors`] — the same
//!   relation `textDocument/implementation` surfaces.
//!
//! Stdlib / synthesised types (no source span) are skipped, so the
//! hierarchy shows only navigable, user-meaningful nodes.

use tower_lsp::lsp_types::{Position, SymbolKind, TypeHierarchyItem, Url};

use axle_diagnostics::Span;
use axle_hir_core::ids::TypeId;

use axle_hir::program::{HirProgram, HirTypeDef};

use axle_lexer::Token;

use super::unit_view::UnitView;
use super::{goto, type_nav};
use crate::hover::render;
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
/// implemented traits, or an trait's parent traits.
pub fn supertypes(doc: &Document, item: &TypeHierarchyItem) -> Vec<TypeHierarchyItem> {
    doc.type_relatives(item, |hir, tid| match hir.types.get(tid.0 as usize) {
        Some((
            _,
            HirTypeDef::Class { base, traits, .. } | HirTypeDef::Exception { base, traits, .. },
        )) => base.iter().copied().chain(traits.iter().copied()).collect(),
        Some((_, HirTypeDef::Trait { extends, .. })) => extends.clone(),
        _ => Vec::new(),
    })
}

/// The direct subtypes of the item's type — every class/trait that
/// extends or implements it.
pub fn subtypes(doc: &Document, item: &TypeHierarchyItem) -> Vec<TypeHierarchyItem> {
    doc.type_relatives(item, type_nav::implementors)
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
        let analysis = self.analysis.as_ref()?;
        let unit = UnitView::of_report(self)?;
        let hir = unit.hir;
        if let Some(node) = analysis
            .span_index
            .smallest_enclosing(self.source_id, offset)
        {
            if let Some((expr, _)) = goto::find_expr_with_fn(hir, node) {
                if let Some(id) = expr
                    .named_type_id()
                    .or_else(|| expr.ty.peel_class_id_through_future())
                {
                    return Some(id);
                }
            }
        }
        // Cursor on a declaration head (`class Foo`) — no expression node. The
        // type's raw span covers only the `class`/`struct`/… keyword, so match
        // the cursor against the *name identifier* recovered from the head.
        (0..hir.types.len()).find_map(|idx| {
            let id = TypeId::new(idx as u32);
            let span = hir.type_def_span(id)?;
            if span.source() != self.source_id {
                return None;
            }
            let name = render::type_name(hir, id)?;
            let name_span = unit.type_name_in_head(span, &name)?;
            (name_span.start() <= offset && offset <= name_span.end()).then_some(id)
        })
    }
}

impl UnitView<'_> {
    /// Locate the type's name identifier within a window from its declaration
    /// head, so a cursor on `Foo` in `class Foo { … }` resolves even though
    /// the raw span covers only the `class` keyword.
    fn type_name_in_head(&self, head: Span, name: &str) -> Option<Span> {
        const WINDOW: usize = 128;
        let file = self.source_map.file(head.source())?;
        let start = head.start() as usize;
        let end = (start + WINDOW).min(file.text.len());
        let slice = file.text.get(start..end)?;
        let toks = axle_lexer::tokenize(slice).ok()?;
        let t = toks
            .iter()
            .find(|t| matches!(&t.token, Token::Identifier(n) if n == name))?;
        Some(Span::with_source(
            head.source(),
            start as u32 + t.span.start(),
            start as u32 + t.span.end(),
        ))
    }

    /// Build a navigable item for `tid`, or `None` for a stdlib / synthesised
    /// type with no source declaration span.
    fn type_item(&self, tid: TypeId, fallback: &Url) -> Option<TypeHierarchyItem> {
        let span = self.hir.type_def_span(tid)?;
        if span.source().is_anonymous() {
            return None;
        }
        let location = self.location_of(span, fallback)?;
        Some(TypeHierarchyItem {
            name: render::type_name(self.hir, tid).unwrap_or_else(|| "?".into()),
            kind: self.type_symbol_kind(tid),
            tags: None,
            detail: None,
            uri: location.uri,
            range: location.range,
            selection_range: location.range,
            data: Some(serde_json::json!(tid.0)),
        })
    }

    /// Map a type's HIR definition to the closest LSP symbol kind.
    fn type_symbol_kind(&self, tid: TypeId) -> SymbolKind {
        match self.hir.types.get(tid.0 as usize).map(|(_, d)| d) {
            Some(HirTypeDef::Class { .. } | HirTypeDef::Exception { .. }) => SymbolKind::CLASS,
            Some(HirTypeDef::Trait { .. }) => SymbolKind::INTERFACE,
            Some(HirTypeDef::Enum { .. }) => SymbolKind::ENUM,
            Some(HirTypeDef::Struct { .. }) => SymbolKind::STRUCT,
            _ => SymbolKind::CLASS,
        }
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
