//! Context-aware completion smoke tests.
//!
//! Each test pokes [`completion::items`] at a precise cursor
//! position and asserts that the returned items match the contract
//! for that context — `.` → members only, `::` → enum variants /
//! module exports, `use std::` → stdlib paths, etc.

use axle_lsp::analysis::analyze_once;
use axle_lsp::completion;
use axle_lsp::document::Document;
use tower_lsp::lsp_types::{CompletionItem, CompletionItemKind, Position};

fn doc_with(source: &str) -> Document {
    let mut d = Document::new(source, 1);
    d.report = Some(analyze_once(source, "/tmp/scratch.axle"));
    d
}

/// Helper — return the labels of the items.
fn labels(items: &[CompletionItem]) -> Vec<&str> {
    items.iter().map(|i| i.label.as_str()).collect()
}

#[test]
fn import_completion_lists_stdlib_root_segments() {
    // Cursor right after `use std::` — segments = ["std"]; we
    // expect items for the children of `std/*` modules (`io`,
    // `lang`, `core`, `collections`, etc.).
    let src = "use std::\n";
    let doc = doc_with(src);
    let pos = Position::new(0, 9); // after `::`
    let items = completion::items(&doc, pos);
    let ls = labels(&items);
    let kinds: Vec<_> = items.iter().map(|i| i.kind).collect();

    // Modules show up as MODULE kind ; we don't strictly require a
    // specific module name (those depend on what's compiled into
    // the bundled stdlib snapshot), but at least one MODULE item
    // must surface and zero keywords / snippets / user fns should
    // leak in.
    assert!(
        kinds.contains(&Some(CompletionItemKind::MODULE)),
        "expected at least one MODULE item in {:?}",
        ls
    );
    assert!(
        !ls.contains(&"fn"),
        "import context must not propose keywords; got {:?}",
        ls
    );
    assert!(
        !ls.contains(&"let"),
        "import context must not propose keywords; got {:?}",
        ls
    );
}

#[test]
fn bare_context_proposes_keywords_and_snippets() {
    // Cursor at column 0 of an empty file → BareIdent context.
    let doc = doc_with("");
    let items = completion::items(&doc, Position::new(0, 0));
    let ls = labels(&items);
    assert!(ls.contains(&"fn"), "missing `fn` keyword in {:?}", ls);
    assert!(ls.contains(&"class"), "missing `class` keyword in {:?}", ls);
    // Snippet should be present.
    let has_snippet = items.iter().any(|i| {
        i.kind == Some(CompletionItemKind::SNIPPET)
            && i.insert_text_format == Some(tower_lsp::lsp_types::InsertTextFormat::SNIPPET)
    });
    assert!(has_snippet, "expected at least one snippet in {:?}", ls);
}

#[test]
fn dot_context_suppresses_keywords() {
    // `let s = "hi"; let n = s.length();` — cursor right after the
    // `.` (column 28 on line 0 of the body). The receiver `s` has
    // type `string`, so member completion should not propose
    // statement keywords like `fn` / `let`.
    //
    // We use a fully-valid file (terminated by `length()`) so the
    // sema pipeline can build a HIR with a typed `s` ; the partial
    // file `s.` doesn't parse and falls into the BareIdent fallback
    // until the LSP grows a last-good-analysis bridge.
    let src = "fn main() : void { let s = \"hi\"; let n = s.length(); }";
    let doc = doc_with(src);
    //                                                     0   ↑ column 43 is right after `.`
    let pos = Position::new(0, 43);
    let items = completion::items(&doc, pos);
    let ls = labels(&items);
    assert!(
        !ls.contains(&"fn"),
        "member-access completion leaked keyword `fn` in {:?}",
        ls
    );
    assert!(
        !ls.contains(&"let"),
        "member-access completion leaked keyword `let` in {:?}",
        ls
    );
    assert!(
        ls.contains(&"length"),
        "expected `length` string method in {:?}",
        ls
    );
}

#[test]
fn type_position_proposes_primitives_only() {
    // `let x : |` — type position. Must include primitives, not
    // statement keywords like `if`/`while`.
    let src = "fn main() : void { let x : \n}\n";
    let doc = doc_with(src);
    // Column right after `:` + space on line 0 — `let x : ` has
    // length 27 + leading "fn main() : void { " (19) = 27. Actually
    // measured: `fn main() : void { let x : ` = 27 chars.
    let pos = Position::new(0, 27);
    let items = completion::items(&doc, pos);
    let ls = labels(&items);
    assert!(ls.contains(&"i32"), "missing i32 in type-pos {:?}", ls);
    assert!(
        ls.contains(&"string"),
        "missing string in type-pos {:?}",
        ls
    );
    assert!(
        !ls.contains(&"if"),
        "type position leaked control-flow keyword `if` in {:?}",
        ls
    );
}
