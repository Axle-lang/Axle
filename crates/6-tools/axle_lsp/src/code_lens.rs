//! `textDocument/codeLens` + `codeLens/resolve`.
//!
//! A reference-count lens sits above every user function ("N references")
//! and an implementor-count lens above every user class / trait
//! ("N implementors"). The counts are computed lazily in `resolve` — the
//! initial `codeLens` pass only emits the ranges + a `data` tag, so the
//! O(uses) walk runs once per *visible* lens, not for the whole file up
//! front. Clicking a lens runs VS Code's `editor.action.showReferences`
//! with the collected locations.
//!
//! A generic's instantiations are separate records of the program. The author
//! wrote one declaration, so an instantiated type carries no lens, and the
//! methods of every instance — which all carry the template's span — share one,
//! keyed by what it sits on.

use std::collections::HashSet;

use tower_lsp::lsp_types::{CodeLens, Command, Location, Range, Url};

use axle_hir::{naming, FunctionId, HirFunctionKind, HirProgram, HirTypeDef, MethodId, TypeId};

use crate::conversions::{to_tower_range, uri_for_source};
use crate::document::Document;
use crate::references::{collect_reference_spans, declaration_span, RefTarget};
use crate::type_nav;

const KIND_REFS: &str = "refs";
const KIND_IMPLS: &str = "impls";

/// What a function lens sits on: the four coordinates of its range.
type LensSite = (u32, u32, u32, u32);

fn lens_site(range: Range) -> LensSite {
    (
        range.start.line,
        range.start.character,
        range.end.line,
        range.end.character,
    )
}

/// Emit an unresolved lens for every user function and class/trait in
/// the active file. The body counts come later, in [`resolve`].
pub fn code_lens(doc: &Document, uri: &Url) -> Vec<CodeLens> {
    let Some(report) = doc.report.as_ref() else {
        return Vec::new();
    };
    let Some(analysis) = report.analysis.as_ref() else {
        return Vec::new();
    };
    let hir = &analysis.hir;
    let mut out = Vec::new();
    let mut seen: HashSet<LensSite> = HashSet::new();

    for f in &hir.functions {
        if naming::is_synthetic_function(&f.name) || f.span.source() != report.source_id {
            continue;
        }
        let Some(span) = declaration_span(hir, &report.source_map, RefTarget::Function(f.id))
        else {
            continue;
        };
        let Some(range) = report
            .source_map
            .span_to_lsp_range(span)
            .map(to_tower_range)
        else {
            continue;
        };
        if !seen.insert(lens_site(range)) {
            continue;
        }
        out.push(CodeLens {
            range,
            command: None,
            data: Some(serde_json::json!({ "k": KIND_REFS, "id": f.id.0, "uri": uri.as_str() })),
        });
    }

    for (idx, (_, def)) in hir.types.iter().enumerate() {
        if !matches!(
            def,
            HirTypeDef::Class { .. } | HirTypeDef::Exception { .. } | HirTypeDef::Trait { .. }
        ) || def.instantiated_from().is_some()
        {
            continue;
        }
        let tid = TypeId::new(idx as u32);
        let Some(span) = hir.type_def_span(tid) else {
            continue;
        };
        if span.source() != report.source_id {
            continue;
        }
        let Some(range) = report
            .source_map
            .span_to_lsp_range(span)
            .map(to_tower_range)
        else {
            continue;
        };
        out.push(CodeLens {
            range,
            command: None,
            data: Some(serde_json::json!({ "k": KIND_IMPLS, "id": tid.0, "uri": uri.as_str() })),
        });
    }

    out
}

/// The document URI stashed in a lens's `data` by [`code_lens`], so
/// `codeLens/resolve` can route to the originating document (the resolve
/// request itself carries no URI).
pub fn lens_uri(lens: &CodeLens) -> Option<Url> {
    let s = lens.data.as_ref()?.get("uri")?.as_str()?;
    Url::parse(s).ok()
}

/// Fill in a lens's command: count the references / implementors and wire
/// `editor.action.showReferences` so a click lists them.
pub fn resolve(doc: &Document, uri: &Url, mut lens: CodeLens) -> CodeLens {
    let command = (|| {
        let report = doc.report.as_ref()?;
        let analysis = report.analysis.as_ref()?;
        let hir = &analysis.hir;
        let (kind, id) = decode(&lens)?;
        let position = lens.range.start;
        let (title, locations) = match kind.as_str() {
            KIND_REFS => {
                let locs = function_reference_locations(hir, &report.source_map, id, uri);
                (count_title(locs.len(), "reference"), locs)
            }
            KIND_IMPLS => {
                let locs = implementor_locations(hir, &report.source_map, TypeId::new(id), uri);
                (count_title(locs.len(), "implementor"), locs)
            }
            _ => return None,
        };
        Some(Command {
            title,
            command: "editor.action.showReferences".into(),
            arguments: Some(vec![
                serde_json::to_value(uri).ok()?,
                serde_json::to_value(position).ok()?,
                serde_json::to_value(locations).ok()?,
            ]),
        })
    })();
    // A lens that can't resolve still needs a command — an empty title
    // keeps the client from re-requesting in a loop.
    lens.command = Some(command.unwrap_or_else(|| Command {
        title: String::new(),
        command: String::new(),
        arguments: None,
    }));
    lens
}

fn decode(lens: &CodeLens) -> Option<(String, u32)> {
    let data = lens.data.as_ref()?;
    let kind = data.get("k")?.as_str()?.to_string();
    let id = data.get("id")?.as_u64()? as u32;
    Some((kind, id))
}

/// `"3 references"` / `"1 reference"` / `"no references"`.
fn count_title(n: usize, noun: &str) -> String {
    match n {
        0 => format!("no {noun}s"),
        1 => format!("1 {noun}"),
        _ => format!("{n} {noun}s"),
    }
}

fn function_reference_locations(
    hir: &HirProgram,
    source_map: &axle_diagnostics::SourceMap,
    fid: u32,
    fallback: &Url,
) -> Vec<Location> {
    let target = reference_target(hir, fid);
    spans_to_locations(
        collect_reference_spans(hir, source_map, target, false),
        source_map,
        fallback,
    )
}

/// The `RefTarget` a function's call sites are keyed under. An instance
/// method is invoked via `HirCallTarget::Method { class, method }`, so its
/// references live under [`RefTarget::Method`] — counting them as a bare
/// `RefTarget::Function` matches nothing and the lens reads "no references".
/// Free functions and `static fn`s dispatch as `HirCallTarget::Function`, so
/// they stay [`RefTarget::Function`]. `MethodId.0` indexes the owning class's
/// `methods` table directly, so the method's position in it is its id.
fn reference_target(hir: &HirProgram, fid: u32) -> RefTarget {
    if let Some(f) = hir.functions.get(fid as usize) {
        if let HirFunctionKind::Method { class, .. } = &f.kind {
            let class = *class;
            if let Some((
                _,
                HirTypeDef::Class { methods, .. } | HirTypeDef::Exception { methods, .. },
            )) = hir.types.get(class.0 as usize)
            {
                if let Some(idx) = methods.iter().position(|m| m.0 == fid) {
                    return RefTarget::Method {
                        class,
                        method: MethodId::new(idx as u32),
                    };
                }
            }
        }
    }
    RefTarget::Function(FunctionId::new(fid))
}

fn implementor_locations(
    hir: &HirProgram,
    source_map: &axle_diagnostics::SourceMap,
    tid: TypeId,
    fallback: &Url,
) -> Vec<Location> {
    let spans = type_nav::implementors(hir, tid)
        .into_iter()
        .filter_map(|t| hir.type_def_span(t))
        .collect::<Vec<_>>();
    spans_to_locations(spans, source_map, fallback)
}

fn spans_to_locations(
    spans: Vec<axle_diagnostics::Span>,
    source_map: &axle_diagnostics::SourceMap,
    fallback: &Url,
) -> Vec<Location> {
    spans
        .into_iter()
        .filter_map(|span| {
            Some(Location {
                uri: uri_for_source(source_map, span.source()).unwrap_or_else(|| fallback.clone()),
                range: to_tower_range(source_map.span_to_lsp_range(span)?),
            })
        })
        .collect()
}
