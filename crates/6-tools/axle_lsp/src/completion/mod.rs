//! `textDocument/completion` — context-aware completion.
//!
//! [`CompletionContext::detect`] classifies what the cursor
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
mod doc_tags;
mod enclosing;
mod import;
mod lexical_state;
mod members;
mod receiver;
mod scope;
mod scoped;
mod snippets;
mod type_ref;

/// How far an analysis' function extents can be believed, shared with
/// signature help's lexical receiver path.
pub(crate) use enclosing::ExtentTrust;
/// Receiver-type resolution by name ([`ReceiverSite::declared_type_of`]),
/// shared with signature help's lexical method path (`receiver.method(`).
/// Re-exported so it reads as one resolution rule, not two copies.
pub(crate) use receiver::ReceiverSite;
/// The stdlib static-method export lookup and the `HirTypeRef` renderer,
/// shared with signature help so a stdlib static's popup is rendered from
/// the same export surface completion proposes — one resolution, one
/// spelling, no drift.
pub(crate) use scoped::stdlib_static_export;
pub(crate) use type_ref::format_type_ref;

use std::collections::HashSet;

use tower_lsp::lsp_types::{
    Command, CompletionItem, CompletionItemLabelDetails, Documentation, InsertTextFormat,
    MarkupContent, MarkupKind, Position,
};

use crate::hover::doc_comments;
use crate::hover::render;
use crate::session::analysis::Analysis;
use crate::session::conversions::position_to_offset;
use crate::session::document::Document;
use crate::session::stdlib::stdlib;
use context::CompletionContext;

/// Compute the completion items for the cursor at `pos` in `doc`.
///
/// `snippets` carries the client's `completionItem.snippetSupport`
/// capability down to the call-completing contexts (members, scoped
/// paths, bare identifiers), which turn a function into a `foo(${1:x})$0`
/// snippet only when it's set.
pub fn items(doc: &Document, pos: Position, snippets: bool) -> Vec<CompletionItem> {
    let offset = position_to_offset(&doc.rope, pos);
    match CompletionContext::detect(&doc.rope, pos) {
        CompletionContext::InString
        | CompletionContext::InComment
        | CompletionContext::DeclaringName => Vec::new(),
        CompletionContext::AfterDot { receiver_end } => {
            members::member_items(doc, receiver_end, snippets)
        }
        CompletionContext::AfterScope { namespace_text } => {
            scoped::scoped_items(doc, &namespace_text, snippets)
        }
        CompletionContext::InImport { segments } => import::import_items(doc, &segments),
        CompletionContext::AfterColon => scope::type_position_items(doc),
        CompletionContext::AfterNew => scope::new_position_items(doc),
        CompletionContext::AfterAt => doc_tags::at_items(doc.path.as_deref()),
        CompletionContext::BareIdent { prefix } => {
            scope::bare_items(doc, &prefix, offset, snippets)
        }
    }
}

/// Completion-list ordering group. The discriminant is the leading digit
/// stamped into `sort_text`, which the client compares lexically — so a
/// lower discriminant sorts first: in-scope bindings above user
/// declarations, then snippets / keywords, then the stdlib surface.
/// Within a group the label breaks ties. This enum is the single source
/// of the ordering; no module hand-mirrors the byte values.
#[repr(u8)]
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum CompletionRank {
    Local = 1,
    User = 2,
    Snippet = 4,
    Keyword = 5,
    Stdlib = 7,
}

/// Stamp `sort_text` so `item` lands in ordering group `rank`.
pub(super) fn ranked(mut item: CompletionItem, rank: CompletionRank) -> CompletionItem {
    item.sort_text = Some(format!("{}_{}", rank as u8, item.label));
    item
}

/// Turn a function completion into a call snippet when the client can
/// render `${…}` tab stops. The single place that maps parameter names
/// to a snippet body, so every call-completing context (members, scoped
/// paths, bare identifiers) stays DRY and consistent; when `enabled` is
/// false the item is returned untouched and inserts the bare name.
///
/// The `editor.action.triggerParameterHints` command is attached
/// unconditionally: a snippet client lands the cursor inside the parens it
/// just inserted, and a non-snippet client commits the bare name with the
/// editor's own auto-bracket placing the cursor between fresh `()`. Either
/// way the signature list should pop without a manual re-trigger, so
/// non-snippet clients reach the same "know your args" surface.
pub(super) fn apply_call_snippet(
    mut item: CompletionItem,
    enabled: bool,
    name: &str,
    placeholders: &[String],
) -> CompletionItem {
    if enabled {
        item.insert_text = Some(render::call_snippet(name, placeholders));
        item.insert_text_format = Some(InsertTextFormat::SNIPPET);
    }
    item.command = Some(Command {
        title: "Trigger Parameter Hints".into(),
        command: "editor.action.triggerParameterHints".into(),
        arguments: None,
    });
    item
}

/// Attach an inline ` : <ReturnType>` to a function-like completion so the
/// popup reads `foo(a: i32) : i64` without expanding the detail. Reserved
/// for callables (functions, methods); a plain variable / field / keyword
/// carries no return type and gets no label detail.
pub(super) fn with_return_type(mut item: CompletionItem, ret: &str) -> CompletionItem {
    item.label_details = Some(CompletionItemLabelDetails {
        detail: Some(format!(" : {ret}")),
        description: None,
    });
    item
}

/// Turn raw stdlib doc text into a Markdown completion `documentation`
/// payload, or `None` when the export carries no doc.
pub(super) fn doc_markup(raw: &Option<String>) -> Option<Documentation> {
    raw.as_ref().map(|text| {
        Documentation::MarkupContent(MarkupContent {
            kind: MarkupKind::Markdown,
            value: doc_comments::render_doc_text(text),
        })
    })
}

// `data` descriptor discriminants for lazy doc resolution
// (`completionItem/resolve`). The `k` field selects how the resolver
// re-fetches a symbol's doc from the stdlib metadata; `m` is the raw
// `/`-separated module path, `n` the symbol name, `c` the owning class
// for a static method.
const DK_FN: &str = "fn";
const DK_TYPE: &str = "type";
const DK_CLASS: &str = "class";
const DK_SMETHOD: &str = "smethod";

/// The lazy-resolve descriptor for a stdlib free function: enough to
/// re-fetch its doc on `completionItem/resolve` without shipping the
/// (potentially large) markdown in the initial completion list.
pub(super) fn fn_data(module_path: &str, name: &str) -> serde_json::Value {
    serde_json::json!({ "k": DK_FN, "m": module_path, "n": name })
}

/// The lazy-resolve descriptor for a stdlib type export.
pub(super) fn type_data(module_path: &str, name: &str) -> serde_json::Value {
    serde_json::json!({ "k": DK_TYPE, "m": module_path, "n": name })
}

/// The lazy-resolve descriptor for a stdlib class export.
pub(super) fn class_data(module_path: &str, name: &str) -> serde_json::Value {
    serde_json::json!({ "k": DK_CLASS, "m": module_path, "n": name })
}

/// The lazy-resolve descriptor for a stdlib class's static method. The
/// method name is the raw `methods`-table entry so the resolver can find
/// its index-aligned doc in `method_docs`.
pub(super) fn smethod_data(module_path: &str, class: &str, method: &str) -> serde_json::Value {
    serde_json::json!({ "k": DK_SMETHOD, "m": module_path, "c": class, "n": method })
}

/// Fill in a completion item's `documentation` on demand from its `data`
/// descriptor — the `completionItem/resolve` round-trip. Doc-bearing
/// stdlib items ship a compact `data` blob instead of their markdown so
/// the initial list stays small; this re-derives the doc only for the one
/// item the client actually highlighted. Robust by construction: a missing
/// or unrecognised descriptor returns the item untouched (never an error,
/// never a panic).
pub fn resolve(mut item: CompletionItem) -> CompletionItem {
    if let Some(doc) = item.data.as_ref().and_then(stdlib_symbol_doc) {
        item.documentation = Some(doc);
    }
    item
}

/// Re-fetch the doc markup for the stdlib symbol named by a `data`
/// descriptor, or `None` when the descriptor is malformed, names an
/// unknown module / symbol, or the symbol carries no doc.
fn stdlib_symbol_doc(data: &serde_json::Value) -> Option<Documentation> {
    let kind = data.get("k")?.as_str()?;
    let module_path = data.get("m")?.as_str()?;
    let name = data.get("n")?.as_str()?;
    let module = stdlib().modules.iter().find(|m| m.path == module_path)?;
    match kind {
        DK_FN => {
            let f = module.hir.functions.iter().find(|f| f.name == name)?;
            doc_markup(&f.doc)
        }
        DK_TYPE => {
            let t = module.hir.types.iter().find(|t| t.name == name)?;
            doc_markup(&t.doc)
        }
        DK_CLASS => {
            let c = module.hir.classes.iter().find(|c| c.name == name)?;
            doc_markup(&c.doc)
        }
        DK_SMETHOD => {
            let class = data.get("c")?.as_str()?;
            let c = module.hir.classes.iter().find(|c| c.name == class)?;
            let idx = c.methods.iter().position(|m| m == name)?;
            doc_markup(&c.method_docs.get(idx).cloned().flatten())
        }
        _ => None,
    }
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

impl Document {
    /// The best single analysis to read symbol *names* from — the current one,
    /// else the last good — projected from [`Document::name_analyses`]. Names
    /// stay valid across a broken edit even though byte offsets don't.
    pub(super) fn names_analysis(&self) -> Option<&Analysis> {
        let analyses = self.name_analyses();
        analyses.first().map(|&(analysis, _)| analysis)
    }

    /// The analysis whose byte offsets match the current rope, with its source
    /// id — the offset-sensitive policy, projected from
    /// [`Document::current_analysis`]. Required for any query that maps a byte
    /// offset to a node (scope of locals, receiver resolution).
    pub(super) fn current_analysis_with_source(
        &self,
    ) -> Option<(&Analysis, axle_diagnostics::SourceId)> {
        self.current_analysis()
            .map(|(report, analysis)| (analysis, report.source_id))
    }
}

#[cfg(test)]
mod tests {
    use super::CompletionRank::*;

    /// The ordering groups must stay strictly increasing: a lower
    /// discriminant sorts first in the client's lexical `sort_text`
    /// comparison. Locking it here means a future reorder can't silently
    /// flip the priority (e.g. push stdlib above in-scope locals).
    #[test]
    fn test_completion_rank_order_is_strictly_increasing() {
        let order = [
            Local as u8,
            User as u8,
            Snippet as u8,
            Keyword as u8,
            Stdlib as u8,
        ];
        assert!(
            order.windows(2).all(|w| w[0] < w[1]),
            "CompletionRank discriminants must strictly increase: {order:?}"
        );
    }
}
