//! `workspace/symbol` handler.
//!
//! Substring-filters the symbols of every open document's HIR against the
//! query. Because each document is analysed as its whole project unit,
//! the results span the project's files once any of them is open. Files
//! belonging to no open project are not indexed — that needs a persistent
//! file-crawler, which is not part of this crate.

use std::collections::HashSet;

use dashmap::DashMap;
use tower_lsp::lsp_types::{Location, SymbolInformation, SymbolKind, Url};

use axle_diagnostics::SourceMap;
use axle_hir::{naming, HirProgram, HirTypeDef};

use crate::conversions;
use crate::document::Document;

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
    // A generic function's instances share the template's span: one symbol per
    // name and place, not one per instance.
    let mut seen: HashSet<(String, String, u32, u32)> = HashSet::new();
    for f in &hir.functions {
        if f.span.source().is_anonymous() {
            continue;
        }
        if naming::is_synthetic_function(&f.name) {
            continue;
        }
        if !name_matches(&f.name, needle) {
            continue;
        }
        if let Some(loc) = location_from_span(uri, f.span, source_map) {
            if !seen.insert(symbol_site(&f.name, &loc)) {
                continue;
            }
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
    for (tid, def) in &hir.types {
        // An instantiated type is a record the compiler made, not a declaration.
        if def.instantiated_from().is_some() {
            continue;
        }
        // Type aliases are transparent name shortcuts — not surfaced as
        // their own symbol (matching the document outline).
        let (name, kind) = match def {
            HirTypeDef::Class { name, .. } | HirTypeDef::Exception { name, .. } => {
                (name, SymbolKind::CLASS)
            }
            HirTypeDef::Struct { name, .. } => (name, SymbolKind::STRUCT),
            HirTypeDef::Trait { name, .. } => (name, SymbolKind::INTERFACE),
            HirTypeDef::Enum { name, .. } => (name, SymbolKind::ENUM),
            HirTypeDef::Alias { .. } => continue,
        };
        if !name_matches(name, needle) {
            continue;
        }
        // Navigation lands on the declaration head (`class Foo`), stamped
        // on the `HirTypeDef` by sema.
        if let Some(loc) = hir
            .type_def_span(*tid)
            .and_then(|s| location_from_span(uri, s, source_map))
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

/// What a symbol sits on: its name and where it starts.
fn symbol_site(name: &str, loc: &Location) -> (String, String, u32, u32) {
    (
        name.to_string(),
        loc.uri.to_string(),
        loc.range.start.line,
        loc.range.start.character,
    )
}

fn name_matches(name: &str, needle: &str) -> bool {
    if needle.is_empty() {
        return true;
    }
    name.to_lowercase().contains(needle)
}

fn location_from_span(
    uri: &Url,
    span: axle_diagnostics::Span,
    source_map: &SourceMap,
) -> Option<Location> {
    let range = source_map.span_to_lsp_range(span)?;
    Some(Location {
        // A symbol may be defined in another project file.
        uri: conversions::uri_for_source(source_map, span.source()).unwrap_or_else(|| uri.clone()),
        range: conversions::to_tower_range(range),
    })
}
