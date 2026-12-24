//! `textDocument/documentSymbol` handler.
//!
//! The outline of one file: its types, each holding its fields, variants and
//! methods, then its free functions. It lists what the author wrote in this file,
//! so a generic appears once and neither an import nor a constructor the compiler
//! made appears at all.

use std::collections::HashSet;

use tower_lsp::lsp_types::{DocumentSymbol, SymbolKind};

use axle_diagnostics::Span;
use axle_hir_core::ids::{FunctionId, TypeId};

use axle_hir::program::{HirField, HirFunction, HirTypeDef};

use crate::hover::render;
use crate::navigation::unit_view::UnitView;
use crate::outline::symbol_kind;
use crate::session::conversions::to_tower_range;
use crate::session::document::Document;

/// The outline of `doc`, empty while no analysis landed.
pub fn symbols(doc: &Document) -> Vec<DocumentSymbol> {
    let Some(report) = &doc.report else {
        return Vec::new();
    };
    let Some(unit) = UnitView::of_report(report) else {
        return Vec::new();
    };

    let types = unit
        .hir
        .types_written_in(report.source_id)
        .filter_map(|(id, def)| unit.type_symbol(id, def));

    // The instances of a generic function all carry the template's span.
    let mut places = HashSet::new();
    let free_functions = unit
        .hir
        .functions_written_in(report.source_id)
        .filter(|f| f.kind.class().is_none())
        .filter(|f| places.insert(f.span))
        .filter_map(|f| unit.function_symbol(f, SymbolKind::FUNCTION));

    types.chain(free_functions).collect()
}

/// One entry of the outline before it takes its wire form.
struct Entry<'a> {
    name: &'a str,
    kind: SymbolKind,
    span: Span,
    detail: Option<String>,
    children: Option<Vec<DocumentSymbol>>,
}

impl UnitView<'_> {
    fn type_symbol(&self, id: TypeId, def: &HirTypeDef) -> Option<DocumentSymbol> {
        self.symbol(Entry {
            name: def.name(),
            kind: symbol_kind::of_type(def)?,
            span: self.hir.type_def_span(id)?,
            detail: None,
            children: Some(self.members(def)),
        })
    }

    /// What the outline nests under a type.
    fn members(&self, def: &HirTypeDef) -> Vec<DocumentSymbol> {
        match def {
            HirTypeDef::Class {
                fields, methods, ..
            }
            | HirTypeDef::Exception {
                fields, methods, ..
            } => {
                let mut members = self.field_symbols(fields);
                members.extend(self.method_symbols(methods));
                members
            }
            HirTypeDef::Struct { fields, .. } => self.field_symbols(fields),
            HirTypeDef::Enum { variants, .. } => variants
                .iter()
                .filter_map(|v| self.named_symbol(&v.name, SymbolKind::ENUM_MEMBER, v.span))
                .collect(),
            HirTypeDef::Trait { methods, .. } => methods
                .iter()
                .filter_map(|m| self.named_symbol(&m.name, SymbolKind::METHOD, m.span))
                .collect(),
            HirTypeDef::Alias { .. } => Vec::new(),
        }
    }

    fn field_symbols(&self, fields: &[HirField]) -> Vec<DocumentSymbol> {
        fields
            .iter()
            .filter_map(|f| self.named_symbol(&f.name, SymbolKind::FIELD, f.span))
            .collect()
    }

    fn method_symbols(&self, methods: &[FunctionId]) -> Vec<DocumentSymbol> {
        methods
            .iter()
            .filter_map(|id| self.hir.try_function(*id))
            .filter_map(|f| self.function_symbol(f, SymbolKind::METHOD))
            .collect()
    }

    fn function_symbol(&self, f: &HirFunction, kind: SymbolKind) -> Option<DocumentSymbol> {
        self.symbol(Entry {
            name: &f.name,
            kind,
            span: f.span,
            detail: Some(render::function_signature(self.hir, f)),
            children: None,
        })
    }

    fn named_symbol(&self, name: &str, kind: SymbolKind, span: Span) -> Option<DocumentSymbol> {
        self.symbol(Entry {
            name,
            kind,
            span,
            detail: None,
            children: None,
        })
    }

    #[allow(deprecated)] // `DocumentSymbol::deprecated` is required on the wire.
    fn symbol(&self, entry: Entry<'_>) -> Option<DocumentSymbol> {
        let range = to_tower_range(self.source_map.span_to_lsp_range(entry.span)?);
        Some(DocumentSymbol {
            name: entry.name.to_string(),
            detail: entry.detail,
            kind: entry.kind,
            tags: None,
            deprecated: None,
            range,
            selection_range: range,
            children: entry.children,
        })
    }
}
