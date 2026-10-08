//! `@`-completion: doc-comment tags and annotation names.
//!
//! Both share the `@` sigil, so a single list serves either context
//! (inside a `/** … */` / `///` doc comment, or on a declaration in
//! code); the editor filters by the partial the user is typing.

use std::path::Path;

use tower_lsp::lsp_types::{CompletionItem, CompletionItemKind};

use super::{ranked, CompletionRank};
use crate::analysis::options_for;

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
/// table, asked of the options the document is analysed under
/// ([`axle_sema::AnalyzeOptions::declaration_annotations`]), never from a copy
/// here.
const LOOP_HINTS: &[(&str, &str)] = &[
    ("vectorize", "@vectorize(width: N) — SIMD a loop"),
    ("unroll", "@unroll(N) — unroll a loop"),
];

/// Completion items proposed right after an `@` in the document at `path`.
/// Labels carry no `@` (it is already in the buffer before the cursor).
pub(super) fn at_items(path: Option<&Path>) -> Vec<CompletionItem> {
    let options = options_for(path);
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
        .chain(options.declaration_annotations());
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
        let items = at_items(None);
        let proposed = |name: &str| items.iter().any(|item| item.label == name);
        for (hint, _) in LOOP_HINTS {
            assert!(proposed(hint), "the loop hint `@{hint}` is not proposed");
        }
        assert!(
            proposed("heat"),
            "the declaration annotation `@heat` is not proposed"
        );
    }

    /// `@wait` is the stdlib's alone: proposed in a source of the stdlib tree
    /// this server was built from, never in a program.
    #[test]
    fn test_at_items_propose_wait_only_in_a_stdlib_source() {
        let stdlib_source = Path::new(axle_stdlib::STDLIB_SOURCE_DIR)
            .join("axle")
            .join("net")
            .join("dns.axle");
        let proposes_wait =
            |path: Option<&Path>| at_items(path).iter().any(|item| item.label == "wait");
        assert!(!proposes_wait(None));
        assert!(!proposes_wait(Some(Path::new("main.axle"))));
        assert!(proposes_wait(Some(stdlib_source.as_path())));
    }
}
