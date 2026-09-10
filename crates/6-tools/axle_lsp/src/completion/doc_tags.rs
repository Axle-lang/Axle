//! `@`-completion: doc-comment tags and annotation names.
//!
//! Both share the `@` sigil, so a single list serves either context
//! (inside a `/** … */` / `///` doc comment, or on a declaration in
//! code); the editor filters by the partial the user is typing.

use tower_lsp::lsp_types::{CompletionItem, CompletionItemKind};

use super::{ranked, CompletionRank};

/// Doc-comment tags — kept in step with the grammar's `doc-tags` rule
/// and the `@param … @return` text the doc renderer recognises.
const DOC_TAGS: &[(&str, &str)] = &[
    ("param", "@param <name> <description>"),
    ("return", "@return <description>"),
    ("returns", "@returns <description>"),
    ("throws", "@throws <Type> <when>"),
    ("deprecated", "@deprecated <reason>"),
    ("since", "@since <version>"),
    ("see", "@see <reference>"),
    ("example", "@example"),
];

/// Annotation names — the compiler-recognised `@Name` / `@Name(args)`
/// attributes on a declaration or loop. Only the four the front-end
/// actually accepts: `@vectorize` / `@unroll` (loop hints, parsed by
/// `statements::parse_loop_annotation`), `@link_name` (FFI symbol
/// override), and `@derive` (expanded at parse time). Any other `@Name`
/// is a parse error, so proposing one would mislead.
const ANNOTATIONS: &[(&str, &str)] = &[
    ("vectorize", "@vectorize(width: N) — SIMD a loop"),
    ("unroll", "@unroll(N) — unroll a loop"),
    ("link_name", "@link_name(\"symbol\") — FFI symbol override"),
    ("derive", "@derive(Trait, …) — synthesise trait impls"),
];

/// Completion items proposed right after an `@`. Labels carry no `@`
/// (it is already in the buffer before the cursor).
pub(super) fn at_items() -> Vec<CompletionItem> {
    let mut out = Vec::with_capacity(DOC_TAGS.len() + ANNOTATIONS.len());
    for (name, detail) in DOC_TAGS {
        out.push(ranked(
            CompletionItem {
                label: (*name).into(),
                kind: Some(CompletionItemKind::KEYWORD),
                detail: Some((*detail).into()),
                ..Default::default()
            },
            CompletionRank::Keyword,
        ));
    }
    for (name, detail) in ANNOTATIONS {
        out.push(ranked(
            CompletionItem {
                label: (*name).into(),
                kind: Some(CompletionItemKind::PROPERTY),
                detail: Some((*detail).into()),
                ..Default::default()
            },
            CompletionRank::Keyword,
        ));
    }
    out
}
