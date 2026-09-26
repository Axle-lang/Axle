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

/// Annotation names: the two loop hints, then exactly
/// [`axle_sema::DECLARATION_ANNOTATIONS`] (sema refuses any other with E0011);
/// the test below holds the table to that vocabulary.
const ANNOTATIONS: &[(&str, &str)] = &[
    ("vectorize", "@vectorize(width: N) — SIMD a loop"),
    ("unroll", "@unroll(N) — unroll a loop"),
    (
        "target",
        "@target(os = \"…\") — compile only for matching targets",
    ),
    (
        "link",
        "@link(symbol = \"…\") — how a declaration binds outside the program",
    ),
    (
        "float",
        "@float(fast | strict | contract) — floating-point mode of this function",
    ),
    (
        "heat",
        "@heat(cold) — this function runs rarely: keep it out of line",
    ),
    (
        "upsert",
        "@upsert(\"role\") — role in a keyed container's lookup-then-update",
    ),
    (
        "layout",
        "@layout(packed) — no padding between fields of an extern record",
    ),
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

#[cfg(test)]
mod tests {
    use super::*;

    /// A declaration annotation sema accepts and the editor never proposes is
    /// a completion hole; one proposed and refused is an E0011 the editor wrote.
    #[test]
    fn test_annotations_cover_exactly_the_declaration_vocabulary() {
        for name in axle_sema::DECLARATION_ANNOTATIONS {
            assert!(
                ANNOTATIONS.iter().any(|(n, _)| n == name),
                "`@{name}` is accepted by sema but not proposed"
            );
        }
        let loop_hints = ["vectorize", "unroll"];
        for (name, _) in ANNOTATIONS {
            assert!(
                loop_hints.contains(name) || axle_sema::DECLARATION_ANNOTATIONS.contains(name),
                "`@{name}` is proposed but sema refuses it"
            );
        }
    }
}
