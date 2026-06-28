//! `textDocument/prepareTypeHierarchy` + `typeHierarchy/{supertypes,subtypes}`.
//!
//! The type graph is read straight off the project-unit `HirProgram`:
//! - *prepare* resolves the cursor to a `TypeId` (the type a value has,
//!   the type a name refers to, or the declaration head under the cursor)
//!   and returns one [`TypeHierarchyItem`] whose `data` stashes the
//!   `TypeId` for the follow-ups.
//! - *supertypes* reads a class's base + interfaces, or an interface's
//!   parents.
//! - *subtypes* reuses [`crate::type_nav::implementors`] — the same
//!   relation `textDocument/implementation` surfaces.
//!
//! Stdlib / synthesised types (no source span) are skipped, so the
//! hierarchy shows only navigable, user-meaningful nodes.

use crate::conversions::{position_to_offset, to_tower_range, uri_for_source};
use crate::document::Document;
use axle_diagnostics::SourceMap;
use axle_hir::{HirProgram, HirTypeDef, TypeId};
use tower_lsp::lsp_types::{Position, SymbolKind, TypeHierarchyItem, Url};

/// Resolve the cursor to the single type-hierarchy root.
pub fn prepare(doc: &Document, uri: &Url, position: Position) -> Option<Vec<TypeHierarchyItem>> {
    let report = doc.report.as_ref()?;
    let analysis = report.analysis.as_ref()?;
    let offset = position_to_offset(&doc.rope, position)?;
    let tid = type_at(
        &analysis.hir,
        &analysis.span_index,
        &report.source_map,
        report.source_id,
        offset,
    )?;
    let item = item_for(&analysis.hir, &report.source_map, tid, uri)?;
    Some(vec![item])
}

/// The direct supertypes of the item's type: a class's base class and
/// implemented interfaces, or an interface's parent interfaces.
pub fn supertypes(doc: &Document, item: &TypeHierarchyItem) -> Vec<TypeHierarchyItem> {
    relatives(doc, item, |hir, tid| match hir.types.get(tid.0 as usize) {
        Some((
            _,
            HirTypeDef::Class {
                base, interfaces, ..
            },
        )) => base
            .iter()
            .copied()
            .chain(interfaces.iter().copied())
            .collect(),
        Some((_, HirTypeDef::Interface { extends, .. })) => extends.clone(),
        _ => Vec::new(),
    })
}

/// The direct subtypes of the item's type — every class/interface that
/// extends or implements it.
pub fn subtypes(doc: &Document, item: &TypeHierarchyItem) -> Vec<TypeHierarchyItem> {
    relatives(doc, item, crate::type_nav::implementors)
}

/// Shared driver: decode the item's `TypeId`, compute related ids via
/// `related`, and materialise each into a navigable item.
fn relatives(
    doc: &Document,
    item: &TypeHierarchyItem,
    related: impl Fn(&HirProgram, TypeId) -> Vec<TypeId>,
) -> Vec<TypeHierarchyItem> {
    let Some(report) = doc.report.as_ref() else {
        return Vec::new();
    };
    let Some(analysis) = report.analysis.as_ref() else {
        return Vec::new();
    };
    let Some(tid) = tid_of_item(item) else {
        return Vec::new();
    };
    related(&analysis.hir, tid)
        .into_iter()
        .filter_map(|t| item_for(&analysis.hir, &report.source_map, t, &item.uri))
        .collect()
}

/// The type the cursor names: the type a value evaluates to, the type a
/// name refers to, or the declaration head the cursor sits in.
fn type_at(
    hir: &HirProgram,
    span_index: &axle_hir::span_index::SpanIndex,
    source_map: &SourceMap,
    source: axle_diagnostics::SourceId,
    offset: u32,
) -> Option<TypeId> {
    if let Some(node) = span_index.smallest_enclosing(source, offset) {
        if let Some((expr, _)) = crate::goto::find_expr_with_fn(hir, node) {
            if let Some(id) = crate::type_nav::named_type_id(&expr)
                .or_else(|| crate::type_nav::user_type_id(&expr.ty))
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
        if span.source() != source {
            return None;
        }
        let name = crate::render::type_name(hir, id)?;
        let name_span = name_token_span(source_map, span, &name)?;
        (name_span.start() <= offset && offset <= name_span.end()).then_some(id)
    })
}

/// Locate the type's name identifier within a window from its declaration
/// head, so a cursor on `Foo` in `class Foo { … }` resolves even though
/// the raw span covers only the `class` keyword.
fn name_token_span(
    source_map: &SourceMap,
    head: axle_diagnostics::Span,
    name: &str,
) -> Option<axle_diagnostics::Span> {
    const WINDOW: usize = 128;
    let file = source_map.file(head.source())?;
    let start = head.start() as usize;
    let end = (start + WINDOW).min(file.text.len());
    let slice = file.text.get(start..end)?;
    let toks = axle_lexer::tokenize(slice).ok()?;
    let t = toks
        .iter()
        .find(|t| matches!(&t.token, axle_lexer::Token::Identifier(n) if n == name))?;
    Some(axle_diagnostics::Span::with_source(
        head.source(),
        start as u32 + t.span.start(),
        start as u32 + t.span.end(),
    ))
}

/// Build a navigable item for `tid`, or `None` for a stdlib / synthesised
/// type with no source declaration span.
fn item_for(
    hir: &HirProgram,
    source_map: &SourceMap,
    tid: TypeId,
    fallback: &Url,
) -> Option<TypeHierarchyItem> {
    let span = hir.type_def_span(tid)?;
    if span.source().is_anonymous() {
        return None;
    }
    let range = to_tower_range(source_map.span_to_lsp_range(span)?);
    let uri = uri_for_source(source_map, span.source()).unwrap_or_else(|| fallback.clone());
    Some(TypeHierarchyItem {
        name: crate::render::type_name(hir, tid).unwrap_or_else(|| "?".into()),
        kind: kind_of(hir, tid),
        tags: None,
        detail: None,
        uri,
        range,
        selection_range: range,
        data: Some(serde_json::json!(tid.0)),
    })
}

/// Map a type's HIR definition to the closest LSP symbol kind.
fn kind_of(hir: &HirProgram, tid: TypeId) -> SymbolKind {
    match hir.types.get(tid.0 as usize).map(|(_, d)| d) {
        Some(HirTypeDef::Class { .. }) => SymbolKind::CLASS,
        Some(HirTypeDef::Interface { .. }) => SymbolKind::INTERFACE,
        Some(HirTypeDef::Enum { .. }) => SymbolKind::ENUM,
        Some(HirTypeDef::Struct { .. }) => SymbolKind::STRUCT,
        _ => SymbolKind::CLASS,
    }
}

/// Recover the `TypeId` stashed in [`item_for`]'s `data`.
fn tid_of_item(item: &TypeHierarchyItem) -> Option<TypeId> {
    let raw: u32 = item
        .data
        .as_ref()
        .and_then(|v| serde_json::from_value(v.clone()).ok())?;
    Some(TypeId::new(raw))
}
