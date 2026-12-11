//! `workspace/symbol` handler.
//!
//! Substring-filters the symbols of every open document's HIR against the
//! query. Because each document is analysed as its whole project unit,
//! the results span the project's files once any of them is open. Files
//! belonging to no open project are not indexed — that needs a persistent
//! file-crawler, which is not part of this crate.

use std::collections::HashSet;

use dashmap::DashMap;
use tower_lsp::lsp_types::{SymbolInformation, SymbolKind, Url};

use axle_diagnostics::{SourceMap, Span};
use axle_hir_core::naming;

use axle_hir::program::HirTypeDef;

use crate::navigation::unit_view::UnitView;
use crate::session::document::Document;

const MAX_RESULTS: usize = 200;

/// Substring-match `query` against every symbol of every open document's
/// project unit. A symbol is listed once however many open documents of the
/// unit carry it: the dedup spans the whole search, not one document.
pub fn search(documents: &DashMap<Url, Document>, query: &str) -> Vec<SymbolInformation> {
    let mut out = Vec::new();
    let mut seen: HashSet<SymbolSite> = HashSet::new();
    let needle = query.to_lowercase();
    for entry in documents.iter() {
        let uri = entry.key();
        let doc = entry.value();
        let Some(report) = &doc.report else {
            continue;
        };
        let Some(view) = UnitView::of_report(report) else {
            continue;
        };
        view.collect_symbols(uri, &needle, &mut seen, &mut out);
        if out.len() >= MAX_RESULTS {
            out.truncate(MAX_RESULTS);
            return out;
        }
    }
    out
}

impl UnitView<'_> {
    #[allow(deprecated)] // SymbolInformation.deprecated is a required field.
    fn collect_symbols(
        &self,
        uri: &Url,
        needle: &str,
        seen: &mut HashSet<SymbolSite>,
        out: &mut Vec<SymbolInformation>,
    ) {
        let (hir, source_map) = (self.hir, self.source_map);
        // A generic function's instances share the template's span: one symbol per
        // name and place, not one per instance.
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
            if let Some(loc) = self.location_of(f.span, uri) {
                if !seen.insert(SymbolSite::of(&f.name, f.span, source_map, uri)) {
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
            let Some(span) = hir.type_def_span(*tid) else {
                continue;
            };
            if let Some(loc) = self.location_of(span, uri) {
                if !seen.insert(SymbolSite::of(name, span, source_map, uri)) {
                    continue;
                }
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
}

/// What a symbol sits on: its name and the declaration's file and start
/// offset. The file comes from the source map, not from the reported URI,
/// because the URI falls back to the open document's own when the path has no
/// `file:` form, and two documents of one file would then never collide.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct SymbolSite {
    name: String,
    file: String,
    start: u32,
}

impl SymbolSite {
    fn of(name: &str, span: Span, source_map: &SourceMap, fallback: &Url) -> Self {
        let file = source_map.file(span.source()).map_or_else(
            || fallback.to_string(),
            |file| file.path.to_string_lossy().into_owned(),
        );
        Self {
            name: name.to_string(),
            file,
            start: span.start(),
        }
    }
}

fn name_matches(name: &str, needle: &str) -> bool {
    if needle.is_empty() {
        return true;
    }
    name.to_lowercase().contains(needle)
}
