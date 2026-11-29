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

use axle_diagnostics::{SourceMap, Span};
use axle_hir::ids::TypeId;
use axle_hir::{HirFunction, HirProgram, HirTypeDef};

use crate::conversions::to_tower_range;
use crate::document::Document;
use crate::render;

#[allow(deprecated)] // DocumentSymbol.deprecated — required field on the wire.
pub fn symbols(doc: &Document) -> Vec<DocumentSymbol> {
    let Some(report) = &doc.report else {
        return Vec::new();
    };
    let Some(analysis) = &report.analysis else {
        return Vec::new();
    };

    // `documentSymbol` is a per-file request, but the HIR is the merged
    // multi-file unit. Filter to this document's source id so a sibling
    // file's (and the stdlib's) symbols don't leak into the outline at
    // bogus positions — mirrors `lints` / `semantic_tokens`.
    let source = report.source_id;

    let mut out = Vec::new();
    // Types first — classes, structs, enums, traits.
    for (tid, def) in &analysis.hir.types {
        if def.instantiated_from().is_some() {
            continue;
        }
        if analysis.hir.type_def_span(*tid).map(|s| s.source()) != Some(source) {
            continue;
        }
        if let Some(sym) = type_symbol(*tid, def, &analysis.hir, &report.source_map) {
            out.push(sym);
        }
    }
    // Top-level functions: a method, constructor or destructor of any type —
    // a class, a struct, an enum, a synthesised `E::from` — belongs to it.
    let mut seen_functions: HashSet<(u32, u32)> = HashSet::new();
    for f in &analysis.hir.functions {
        if f.kind.class().is_some() {
            continue;
        }
        if f.span.source() != source || !seen_functions.insert((f.span.start(), f.span.end())) {
            continue;
        }
        if let Some(sym) =
            function_symbol(f, SymbolKind::FUNCTION, &report.source_map, &analysis.hir)
        {
            out.push(sym);
        }
    }
    out
}

#[allow(deprecated)]
fn type_symbol(
    id: TypeId,
    def: &HirTypeDef,
    hir: &HirProgram,
    source_map: &SourceMap,
) -> Option<DocumentSymbol> {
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
                if let Some(sym) = simple_symbol(&f.name, SymbolKind::FIELD, f.span, source_map) {
                    children.push(sym);
                }
            }
            for &mid in methods {
                if let Some(method) = hir.functions.get(mid.0 as usize) {
                    if let Some(sym) = function_symbol(method, SymbolKind::METHOD, source_map, hir)
                    {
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
                .filter_map(|f| simple_symbol(&f.name, SymbolKind::FIELD, f.span, source_map))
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
                .filter_map(|v| simple_symbol(&v.name, SymbolKind::ENUM_MEMBER, v.span, source_map))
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
                .filter_map(|m| simple_symbol(&m.name, SymbolKind::METHOD, m.span, source_map))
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
fn function_symbol(
    f: &HirFunction,
    kind: SymbolKind,
    source_map: &SourceMap,
    hir: &HirProgram,
) -> Option<DocumentSymbol> {
    if f.span.source().is_anonymous() {
        return None;
    }
    let range = to_tower_range(source_map.span_to_lsp_range(f.span)?);
    Some(DocumentSymbol {
        name: f.name.clone(),
        detail: Some(render::function_signature(hir, f)),
        kind,
        tags: None,
        deprecated: None,
        range,
        selection_range: range,
        children: None,
    })
}

#[allow(deprecated)]
fn simple_symbol(
    name: &str,
    kind: SymbolKind,
    span: Span,
    source_map: &SourceMap,
) -> Option<DocumentSymbol> {
    if span.source().is_anonymous() {
        return None;
    }
    let range = to_tower_range(source_map.span_to_lsp_range(span)?);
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
