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

use axle_diagnostics::{SourceMap, Span};
use axle_hir_core::naming;

use crate::navigation::unit_view::UnitView;
use crate::outline::symbol_kind;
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
    /// Adds the declarations of the whole project unit whose name matches
    /// `needle`. The instances of a generic share the template's place, and `seen`
    /// keeps one of them.
    fn collect_symbols(
        &self,
        uri: &Url,
        needle: &str,
        seen: &mut HashSet<SymbolSite>,
        out: &mut Vec<SymbolInformation>,
    ) {
        let matching = self
            .function_declarations()
            .chain(self.type_declarations())
            .filter(|declared| name_matches(declared.name, needle));

        for declared in matching {
            let Some(location) = self.location_of(declared.span, uri) else {
                continue;
            };
            let site = SymbolSite::of(declared.name, declared.span, self.source_map, uri);
            if seen.insert(site) {
                out.push(declared.into_symbol(location));
            }
        }
    }

    fn function_declarations(&self) -> impl Iterator<Item = Declared<'_>> {
        self.hir
            .functions
            .iter()
            .filter(|f| f.span.is_source() && !f.span.source().is_anonymous())
            .filter(|f| !naming::is_synthetic_function(&f.name))
            .map(|f| Declared {
                name: &f.name,
                kind: SymbolKind::FUNCTION,
                span: f.span,
            })
    }

    fn type_declarations(&self) -> impl Iterator<Item = Declared<'_>> {
        self.hir
            .types
            .iter()
            .filter(|(_, def)| def.instantiated_from().is_none())
            .filter_map(|(id, def)| {
                Some(Declared {
                    name: def.name(),
                    kind: symbol_kind::of_type(def)?,
                    span: self
                        .hir
                        .type_def_span(*id)
                        .filter(|span| span.is_source())?,
                })
            })
    }
}

/// A declaration the search can answer with.
struct Declared<'a> {
    name: &'a str,
    kind: SymbolKind,
    span: Span,
}

impl Declared<'_> {
    #[allow(deprecated)] // `SymbolInformation::deprecated` is required on the wire.
    fn into_symbol(self, location: Location) -> SymbolInformation {
        SymbolInformation {
            name: self.name.to_string(),
            kind: self.kind,
            tags: None,
            deprecated: None,
            location,
            container_name: None,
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
    name.to_lowercase().contains(needle)
}
