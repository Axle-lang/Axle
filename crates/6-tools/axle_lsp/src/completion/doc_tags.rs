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

/// The loop hints — read by the parser straight into the loop, so not in
/// sema's annotation table. Every declaration annotation comes from that
/// table ([`axle_sema::declaration_annotations`]), never from a copy here.
const LOOP_HINTS: &[(&str, &str)] = &[
    ("vectorize", "@vectorize(width: N) — SIMD a loop"),
    ("unroll", "@unroll(N) — unroll a loop"),
];

/// Completion items proposed right after an `@`. Labels carry no `@`
/// (it is already in the buffer before the cursor).
pub(super) fn at_items() -> Vec<CompletionItem> {
    let mut out = Vec::with_capacity(DOC_TAGS.len() + LOOP_HINTS.len());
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
    let annotations = LOOP_HINTS
        .iter()
        .copied()
        .chain(axle_sema::declaration_annotations());
    for (name, detail) in annotations {
        out.push(ranked(
            CompletionItem {
                label: name.into(),
                kind: Some(CompletionItemKind::PROPERTY),
                detail: Some(detail.into()),
                ..Default::default()
            },
            CompletionRank::Keyword,
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Both halves reach the list: a loop hint, which sema's declaration table
    /// does not carry, and a declaration annotation, named here rather than
    /// read from the table the list is built from, so dropping either source
    /// reddens this.
    #[test]
    fn test_at_items_propose_loop_hints_and_declaration_annotations() {
        let items = at_items();
        let proposed = |name: &str| items.iter().any(|item| item.label == name);
        for (hint, _) in LOOP_HINTS {
            assert!(proposed(hint), "the loop hint `@{hint}` is not proposed");
        }
        assert!(
            proposed("heat"),
            "the declaration annotation `@heat` is not proposed"
        );
    }
}
