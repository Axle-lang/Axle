//! `textDocument/completion` — context-aware completion.
//!
//! [`detect_context`](context::detect_context) classifies what the cursor
//! sits in (member access, scoped path, `use` path, type position, `new`,
//! bare identifier) from a lightweight rope scan, and each context is
//! served by a focused submodule:
//!
//! - [`members`] → members of a `receiver.|` type, and `Namespace::|`;
//! - [`import`]  → `use a::b::|` stdlib paths + local project modules;
//! - [`scope`]   → bare identifiers, type / `new` positions, keywords,
//!   snippets, in-scope locals/params, and the stdlib surface;
//! - [`type_ref`] → rendering of the pre-sema stdlib `HirTypeRef` surface.
//!
//! This module owns the dispatch ([`items`]) and the helpers shared
//! across contexts (ranking, dedup, the analysis selectors).

mod context;
mod import;
mod members;
mod scope;
mod type_ref;

use crate::analysis::Analysis;
use crate::conversions::position_to_offset;
use crate::document::Document;
use axle_hir::{HirFunction, HirProgram};
use std::collections::HashSet;
use tower_lsp::lsp_types::{CompletionItem, Documentation, MarkupContent, MarkupKind, Position};

use context::CompletionContext;

/// Compute the completion items for the cursor at `pos` in `doc`.
pub fn items(doc: &Document, pos: Position) -> Vec<CompletionItem> {
    let offset = position_to_offset(&doc.rope, pos);
    match context::detect_context(&doc.rope, pos) {
        CompletionContext::InString | CompletionContext::InComment => Vec::new(),
        CompletionContext::AfterDot { receiver_end } => members::member_items(doc, receiver_end),
        CompletionContext::AfterScope { namespace_text } => {
            members::scoped_items(doc, &namespace_text)
        }
        CompletionContext::InImport { segments } => import::import_items(doc, &segments),
        CompletionContext::AfterColon => scope::type_position_items(doc),
        CompletionContext::AfterNew => scope::new_position_items(doc),
        CompletionContext::BareIdent { prefix } => scope::bare_items(doc, &prefix, offset),
    }
}

/// Completion-list ordering. `sort_text` is compared lexically by the
/// client, so a single leading digit groups items: in-scope bindings
/// rank above user declarations, then keywords / snippets, then the
/// stdlib surface. Within a group the label breaks ties.
pub(super) mod rank {
    pub(crate) const LOCAL: u8 = 1;
    pub(crate) const USER: u8 = 2;
    pub(crate) const SNIPPET: u8 = 4;
    pub(crate) const KEYWORD: u8 = 5;
    pub(crate) const STDLIB: u8 = 7;
}

/// Stamp `sort_text` so `item` lands in ordering group `rank`.
pub(super) fn ranked(mut item: CompletionItem, rank: u8) -> CompletionItem {
    item.sort_text = Some(format!("{rank}_{}", item.label));
    item
}

/// Turn raw stdlib doc text into a Markdown completion `documentation`
/// payload, or `None` when the export carries no doc.
pub(super) fn doc_markup(raw: &Option<String>) -> Option<Documentation> {
    raw.as_ref().map(|text| {
        Documentation::MarkupContent(MarkupContent {
            kind: MarkupKind::Markdown,
            value: crate::doc_comments::render_doc_text(text),
        })
    })
}

/// Drop duplicate labels, keeping the first (highest-ranked) of each.
/// The stdlib prelude lists the same name from several modules and a
/// user symbol may shadow a stdlib one — show each label once.
pub(super) fn dedup_by_label(items: Vec<CompletionItem>) -> Vec<CompletionItem> {
    let mut seen = HashSet::new();
    items
        .into_iter()
        .filter(|i| seen.insert((i.label.clone(), format!("{:?}", i.kind))))
        .collect()
}

/// The analysis to read symbol *names* from: the current one, or the
/// last successful one when the file is mid-edit and doesn't compile.
/// Names stay valid across a broken edit even though byte offsets
/// don't — enough for completion labels.
pub(super) fn names_analysis(doc: &Document) -> Option<&Analysis> {
    doc.report
        .as_ref()
        .and_then(|r| r.analysis.as_ref())
        .or(doc.last_good_analysis.as_ref())
}

/// The analysis whose byte offsets match the current rope, with its
/// source id. Required for any offset-sensitive query (scope of
/// locals, receiver resolution); `None` while the file doesn't compile.
pub(super) fn current_analysis(doc: &Document) -> Option<(&Analysis, axle_diagnostics::SourceId)> {
    let report = doc.report.as_ref()?;
    let analysis = report.analysis.as_ref()?;
    Some((analysis, report.source_id))
}

/// Render a user function's signature for a completion detail.
pub(super) fn format_user_function_sig(f: &HirFunction, hir: &HirProgram) -> String {
    let params: Vec<_> = f
        .params
        .iter()
        .map(|p| format!("{}: {}", p.name, crate::render::render_type(hir, &p.ty)))
        .collect();
    format!(
        "fn {}({}) : {}",
        f.name,
        params.join(", "),
        crate::render::render_type(hir, &f.return_type),
    )
}
