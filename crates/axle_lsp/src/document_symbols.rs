//! `textDocument/documentSymbol` handler.
//!
//! Walks the top level of `HirProgram` and produces a flat
//! `Vec<DocumentSymbol>`. Classes nest their methods and fields;
//! everything else (top-level functions, structs, enums,
//! interfaces, aliases) appears at the root. Symbols defined in
//! anonymous source ids (synthetic ctors, etc.) are skipped.

use crate::conversions::to_tower_range;
use crate::document::Document;
use axle_diagnostics::{SourceMap, Span};
use axle_hir::{HirFunction, HirProgram, HirTypeDef};
use tower_lsp::lsp_types::{DocumentSymbol, SymbolKind};

#[allow(deprecated)] // DocumentSymbol.deprecated — required field on the wire.
pub fn symbols(doc: &Document) -> Vec<DocumentSymbol> {
    let Some(report) = &doc.report else {
        return Vec::new();
    };
    let Some(analysis) = &report.analysis else {
        return Vec::new();
    };

    let mut out = Vec::new();
    // Classes own their methods; collect method function-ids first
    // so we can skip them when listing top-level functions.
    let mut method_fn_ids = std::collections::HashSet::new();
    for (_, def) in &analysis.hir.types {
        if let HirTypeDef::Class { methods, .. } = def {
            for m in methods {
                method_fn_ids.insert(*m);
            }
        }
    }

    // Types first — classes, structs, enums, interfaces.
    for (_, def) in &analysis.hir.types {
        if let Some(sym) = type_symbol(def, &analysis.hir, &report.source_map) {
            out.push(sym);
        }
    }
    // Top-level functions not already claimed by a class.
    for f in &analysis.hir.functions {
        if method_fn_ids.contains(&f.id) {
            continue;
        }
        if f.span.source().is_anonymous() {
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
        } => {
            let span = class_span(methods, fields, hir)?;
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
            let span = fields.first()?.span;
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
        HirTypeDef::Enum { name, variants } => {
            let span = variants.first()?.span;
            let children: Vec<_> = variants
                .iter()
                .filter_map(|v| {
                    simple_symbol(&v.name, SymbolKind::ENUM_MEMBER, v.span, source_map)
                })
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
        HirTypeDef::Interface { name, methods } => {
            let span = methods.first()?.span;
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
        HirTypeDef::Alias { .. } => None,
    }
}

fn class_span(
    methods: &[axle_hir::FunctionId],
    fields: &[axle_hir::HirField],
    hir: &HirProgram,
) -> Option<Span> {
    if let Some(&mid) = methods.first() {
        if let Some(f) = hir.functions.get(mid.0 as usize) {
            return Some(f.span);
        }
    }
    fields.first().map(|f| f.span)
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
        detail: Some(fn_signature(f, hir)),
        kind,
        tags: None,
        deprecated: None,
        range,
        selection_range: range,
        children: None,
    })
}

fn fn_signature(f: &HirFunction, hir: &HirProgram) -> String {
    let params: Vec<_> = f
        .params
        .iter()
        .map(|p| format!("{}: {}", p.name, crate::hover::format_type(&p.ty, hir)))
        .collect();
    format!(
        "fn {}({}) : {}",
        f.name,
        params.join(", "),
        crate::hover::format_type(&f.return_type, hir)
    )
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
