//! `workspace/symbol` handler.
//!
//! Fuzzy-filters every symbol from every currently-open document
//! against the query string. Without a persistent workspace index
//! this only knows about files the client has sent a `didOpen` for —
//! good enough for day-to-day editing, insufficient for
//! navigate-to-any-definition in a monorepo. That bigger case
//! requires the salsa layer and a file-crawler — spec §23.

use crate::document::Document;
use axle_diagnostics::SourceMap;
use axle_hir::{HirProgram, HirTypeDef};
use dashmap::DashMap;
use tower_lsp::lsp_types::{Location, SymbolInformation, SymbolKind, Url};

const MAX_RESULTS: usize = 200;

pub fn search(documents: &DashMap<Url, Document>, query: &str) -> Vec<SymbolInformation> {
    let mut out = Vec::new();
    let needle = query.to_lowercase();
    for entry in documents.iter() {
        let uri = entry.key();
        let doc = entry.value();
        let Some(report) = &doc.report else {
            continue;
        };
        let Some(analysis) = &report.analysis else {
            continue;
        };
        collect_symbols(uri, &analysis.hir, &report.source_map, &needle, &mut out);
        if out.len() >= MAX_RESULTS {
            out.truncate(MAX_RESULTS);
            return out;
        }
    }
    out
}

#[allow(deprecated)] // SymbolInformation.deprecated is a required field.
fn collect_symbols(
    uri: &Url,
    hir: &HirProgram,
    source_map: &SourceMap,
    needle: &str,
    out: &mut Vec<SymbolInformation>,
) {
    for f in &hir.functions {
        if f.span.source().is_anonymous() {
            continue;
        }
        if f.name.contains("::__") {
            continue;
        }
        if !matches(&f.name, needle) {
            continue;
        }
        if let Some(loc) = location_from_span(uri, f.span, source_map) {
            out.push(SymbolInformation {
                name: f.name.clone(),
                kind: SymbolKind::FUNCTION,
                tags: None,
                deprecated: None,
                location: loc,
                container_name: None,
            });
        }
    }
    for (_, def) in &hir.types {
        let name = match def {
            HirTypeDef::Class { name, .. }
            | HirTypeDef::Struct { name, .. }
            | HirTypeDef::Interface { name, .. }
            | HirTypeDef::Enum { name, .. }
            | HirTypeDef::Alias { name, .. } => name,
        };
        if !matches(name, needle) {
            continue;
        }
        let kind = match def {
            HirTypeDef::Class { .. } => SymbolKind::CLASS,
            HirTypeDef::Struct { .. } => SymbolKind::STRUCT,
            HirTypeDef::Interface { .. } => SymbolKind::INTERFACE,
            HirTypeDef::Enum { .. } => SymbolKind::ENUM,
            HirTypeDef::Alias { .. } => SymbolKind::CLASS,
        };
        // Types don't carry a primary span — pick the first field/method span.
        if let Some(loc) = first_span(def, hir).and_then(|s| location_from_span(uri, s, source_map))
        {
            out.push(SymbolInformation {
                name: name.clone(),
                kind,
                tags: None,
                deprecated: None,
                location: loc,
                container_name: None,
            });
        }
    }
}

fn matches(name: &str, needle: &str) -> bool {
    if needle.is_empty() {
        return true;
    }
    name.to_lowercase().contains(needle)
}

fn first_span(def: &HirTypeDef, hir: &HirProgram) -> Option<axle_diagnostics::Span> {
    match def {
        HirTypeDef::Class {
            methods, fields, ..
        } => {
            if let Some(&mid) = methods.first() {
                if let Some(f) = hir.functions.get(mid.0 as usize) {
                    return Some(f.span);
                }
            }
            fields.first().map(|f| f.span)
        }
        HirTypeDef::Struct { fields, .. } => fields.first().map(|f| f.span),
        HirTypeDef::Interface { methods, .. } => methods.first().map(|m| m.span),
        HirTypeDef::Enum { variants, .. } => variants.first().map(|v| v.span),
        HirTypeDef::Alias { .. } => None,
    }
}

fn location_from_span(
    uri: &Url,
    span: axle_diagnostics::Span,
    source_map: &SourceMap,
) -> Option<Location> {
    let range = source_map.span_to_lsp_range(span)?;
    Some(Location {
        uri: uri.clone(),
        range: crate::conversions::to_tower_range(range),
    })
}
