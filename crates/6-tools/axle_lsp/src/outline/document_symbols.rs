//! `textDocument/documentSymbol` handler.
//!
//! Walks the top level of `HirProgram` and produces a flat
//! `Vec<DocumentSymbol>`. Classes nest their methods and fields;
//! everything else (top-level functions, structs, enums,
//! traits, aliases) appears at the root. Symbols defined in
//! anonymous source ids (synthetic ctors, etc.) are skipped. A generic
//! appears once: its instantiated types are records the compiler made, and its
//! instantiated functions carry the template's span.

use std::collections::HashSet;

use tower_lsp::lsp_types::{DocumentSymbol, SymbolKind};

use axle_diagnostics::Span;
use axle_hir_core::ids::TypeId;

use axle_hir::program::{HirFunction, HirTypeDef};

use crate::hover::render;
use crate::navigation::unit_view::UnitView;
use crate::session::conversions::to_tower_range;
use crate::session::document::Document;

#[allow(deprecated)] // DocumentSymbol.deprecated — required field on the wire.
pub fn symbols(doc: &Document) -> Vec<DocumentSymbol> {
    let Some(report) = &doc.report else {
        return Vec::new();
    };
    let Some(view) = UnitView::of_report(report) else {
        return Vec::new();
    };
    let hir = view.hir;

    // `documentSymbol` is a per-file request, but the HIR is the merged
    // multi-file unit. Filter to this document's source id so a sibling
    // file's (and the stdlib's) symbols don't leak into the outline at
    // bogus positions — mirrors `lints` / `semantic_tokens`.
    let source = report.source_id;

    let mut out = Vec::new();
    // Types first — classes, structs, enums, traits.
    for (tid, def) in &hir.types {
        if def.instantiated_from().is_some() {
            continue;
        }
        if hir.type_def_span(*tid).map(|s| s.source()) != Some(source) {
            continue;
        }
        if let Some(sym) = view.type_symbol(*tid, def) {
            out.push(sym);
        }
    }
    // Top-level functions: a method, constructor or destructor of any type —
    // a class, a struct, an enum, a synthesised `E::from` — belongs to it.
    let mut seen_functions: HashSet<(u32, u32)> = HashSet::new();
    for f in &hir.functions {
        if f.kind.class().is_some() {
            continue;
        }
        if f.span.source() != source || !seen_functions.insert((f.span.start(), f.span.end())) {
            continue;
        }
        if let Some(sym) = view.function_symbol(f, SymbolKind::FUNCTION) {
            out.push(sym);
        }
    }
    out
}

/// The outline entries of one project unit.
impl UnitView<'_> {
    #[allow(deprecated)]
    fn type_symbol(&self, id: TypeId, def: &HirTypeDef) -> Option<DocumentSymbol> {
        let (hir, source_map) = (self.hir, self.source_map);
        match def {
            HirTypeDef::Class {
                name,
                fields,
                methods,
                ..
            }
            | HirTypeDef::Exception {
                name,
                fields,
                methods,
                ..
            } => {
                let span = hir.type_def_span(id)?;
                let mut children = Vec::new();
                for f in fields {
                    if let Some(sym) = self.simple_symbol(&f.name, SymbolKind::FIELD, f.span) {
                        children.push(sym);
                    }
                }
                for &mid in methods {
                    if let Some(method) = hir.functions.get(mid.0 as usize) {
                        if let Some(sym) = self.function_symbol(method, SymbolKind::METHOD) {
                            children.push(sym);
                        }
                    }
                }
                let sym = DocumentSymbol {
                    name: name.clone(),
                    detail: None,
                    kind: SymbolKind::CLASS,
                    tags: None,
                    deprecated: None,
                    range: to_tower_range(source_map.span_to_lsp_range(span)?),
                    selection_range: to_tower_range(source_map.span_to_lsp_range(span)?),
                    children: Some(children),
                };
                Some(sym)
            }
            HirTypeDef::Struct { name, fields, .. } => {
                let span = hir.type_def_span(id)?;
                let children: Vec<_> = fields
                    .iter()
                    .filter_map(|f| self.simple_symbol(&f.name, SymbolKind::FIELD, f.span))
                    .collect();
                Some(DocumentSymbol {
                    name: name.clone(),
                    detail: None,
                    kind: SymbolKind::STRUCT,
                    tags: None,
                    deprecated: None,
                    range: to_tower_range(source_map.span_to_lsp_range(span)?),
                    selection_range: to_tower_range(source_map.span_to_lsp_range(span)?),
                    children: Some(children),
                })
            }
            HirTypeDef::Enum { name, variants, .. } => {
                let span = hir.type_def_span(id)?;
                let children: Vec<_> = variants
                    .iter()
                    .filter_map(|v| self.simple_symbol(&v.name, SymbolKind::ENUM_MEMBER, v.span))
                    .collect();
                Some(DocumentSymbol {
                    name: name.clone(),
                    detail: None,
                    kind: SymbolKind::ENUM,
                    tags: None,
                    deprecated: None,
                    range: to_tower_range(source_map.span_to_lsp_range(span)?),
                    selection_range: to_tower_range(source_map.span_to_lsp_range(span)?),
                    children: Some(children),
                })
            }
            HirTypeDef::Trait { name, methods, .. } => {
                let span = hir.type_def_span(id)?;
                let children: Vec<_> = methods
                    .iter()
                    .filter_map(|m| self.simple_symbol(&m.name, SymbolKind::METHOD, m.span))
                    .collect();
                Some(DocumentSymbol {
                    name: name.clone(),
                    detail: None,
                    kind: SymbolKind::INTERFACE,
                    tags: None,
                    deprecated: None,
                    range: to_tower_range(source_map.span_to_lsp_range(span)?),
                    selection_range: to_tower_range(source_map.span_to_lsp_range(span)?),
                    children: Some(children),
                })
            }
            // Type aliases are transparent name shortcuts — not shown as
            // their own outline entry (matching `workspace/symbol`).
            HirTypeDef::Alias { .. } => None,
        }
    }

    #[allow(deprecated)]
    fn function_symbol(&self, f: &HirFunction, kind: SymbolKind) -> Option<DocumentSymbol> {
        if f.span.source().is_anonymous() {
            return None;
        }
        let range = to_tower_range(self.source_map.span_to_lsp_range(f.span)?);
        Some(DocumentSymbol {
            name: f.name.clone(),
            detail: Some(render::function_signature(self.hir, f)),
            kind,
            tags: None,
            deprecated: None,
            range,
            selection_range: range,
            children: None,
        })
    }

    #[allow(deprecated)]
    fn simple_symbol(&self, name: &str, kind: SymbolKind, span: Span) -> Option<DocumentSymbol> {
        if span.source().is_anonymous() {
            return None;
        }
        let range = to_tower_range(self.source_map.span_to_lsp_range(span)?);
        Some(DocumentSymbol {
            name: name.into(),
            detail: None,
            kind,
            tags: None,
            deprecated: None,
            range,
            selection_range: range,
            children: None,
        })
    }
}
