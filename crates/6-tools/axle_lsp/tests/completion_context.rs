//! Context-aware completion smoke tests.
//!
//! Each test pokes [`completion::items`] at a precise cursor
//! position and asserts that the returned items match the contract
//! for that context — `.` → members only, `::` → enum variants /
//! module exports, `use std::` → stdlib paths, etc.

use tower_lsp::lsp_types::{CompletionItem, CompletionItemKind, Position};

use axle_lsp::analysis::analyze_once;
use axle_lsp::completion;
use axle_lsp::document::Document;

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
    let items = completion::items(&doc, pos, false);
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
fn use_completion_drills_into_submodule_symbols() {
    // `use std::collections::|` — `HashMap` lives in the `hashmap`
    // submodule yet imports by bare name, so it must be proposed
    // alongside the drill-down submodule segments.
    let src = "use std::collections::\n";
    let doc = doc_with(src);
    let items = completion::items(&doc, Position::new(0, 22), false); // after the last `::`
    let ls = labels(&items);
    assert!(
        ls.contains(&"HashMap"),
        "expected reachable class `HashMap` in {:?}",
        ls
    );
    assert!(
        ls.iter().any(|l| *l == "hashmap" || *l == "arraylist"),
        "expected a drill-down submodule segment in {:?}",
        ls
    );
    assert!(
        !ls.contains(&"fn"),
        "import context must not propose keywords; got {:?}",
        ls
    );
}

#[test]
fn use_completion_root_lists_modules_not_every_symbol() {
    // `use std::|` — only module segments, not the whole library.
    let src = "use std::\n";
    let doc = doc_with(src);
    let items = completion::items(&doc, Position::new(0, 9), false);
    let ls = labels(&items);
    assert!(
        items
            .iter()
            .any(|i| i.kind == Some(CompletionItemKind::MODULE)),
        "expected module segments in {:?}",
        ls
    );
    assert!(
        !ls.contains(&"HashMap"),
        "the bare root must not flood symbols; got {:?}",
        ls
    );
}

#[test]
fn bare_context_proposes_keywords_and_snippets() {
    // Cursor at column 0 of an empty file → BareIdent context.
    let doc = doc_with("");
    let items = completion::items(&doc, Position::new(0, 0), false);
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
    // `let s = "hi"; let n = s.length;` — cursor right after the
    // `.`. The receiver `s` has type `string`, so member completion
    // should propose the string member surface (the `length` property
    // among them) and not statement keywords like `fn` / `let`.
    //
    // We use a fully-valid file so the sema pipeline can build a HIR
    // with a typed `s`; the partial file `s.` doesn't parse and falls
    // into the BareIdent fallback until the LSP grows a last-good-
    // analysis bridge.
    let src = "fn main() : void { let s = \"hi\"; let n = s.length; }";
    let doc = doc_with(src);
    //                                                     0   ↑ column 43 is right after `.`
    let pos = Position::new(0, 43);
    let items = completion::items(&doc, pos, false);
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
        "expected `length` string property in {:?}",
        ls
    );
}

#[test]
fn dot_context_numeric_proposes_to_string() {
    // A numeric receiver proposes the primitive `toString()` method
    // (mirrors sema's `try_numeric_method`), not statement keywords.
    let src = "fn main() : void { let mut n = 1; let mut s = n.toString(); }";
    let doc = doc_with(src);
    let dot = src.find("n.toString").unwrap() + 2; // right after `n.`
    let items = completion::items(&doc, Position::new(0, dot as u32), false);
    let ls = labels(&items);
    assert!(
        ls.contains(&"toString"),
        "numeric receiver should propose `toString`, got {:?}",
        ls
    );
    assert!(
        !ls.contains(&"fn"),
        "member completion must not leak keywords, got {:?}",
        ls
    );
}

/// The arm ordering in `completion::members` is load-bearing and nothing else
/// pins it. `HirType::String` is matched **before** the
/// `admits_receiver` guard; reorder the two and a string receiver falls into
/// the numeric arm, whose `filter(receiver == String)` finds no row — string
/// completion silently empties, every existing assertion still passes, and the
/// author reads it as "this method does not exist".
///
/// `toString` alone cannot see that: it is on both surfaces. So the assertion
/// names a method only the string table carries.
#[test]
fn dot_context_string_proposes_a_string_only_method() {
    let src = r#"fn main() : void { let mut s = "ab"; let mut n = s.toI32(); }"#;
    let doc = doc_with(src);
    let dot = src.find("s.toI32").unwrap() + 2; // right after `s.`
    let items = completion::items(&doc, Position::new(0, dot as u32), false);
    let ls = labels(&items);
    assert!(
        ls.contains(&"toI32"),
        "a string receiver must propose the string surface, not the numeric one, got {:?}",
        ls
    );
}

#[test]
fn bare_completion_auto_imports_unimported_class() {
    // `HashMap` isn't in the prelude and isn't imported here, so its
    // bare-identifier completion carries an auto-import edit.
    let src = "fn main() : void {  }";
    let doc = doc_with(src);
    let items = completion::items(&doc, Position::new(0, 18), false); // inside the body
    let hashmap = items
        .iter()
        .find(|i| i.label == "HashMap")
        .expect("HashMap proposed");
    let edits = hashmap
        .additional_text_edits
        .as_ref()
        .expect("auto-import edit present");
    assert!(
        edits[0].new_text.contains("use std::collections")
            && edits[0].new_text.contains("HashMap;"),
        "edit: {:?}",
        edits[0].new_text
    );
}

#[test]
fn bare_completion_skips_import_when_already_imported() {
    let src = "use std::collections::hashmap::HashMap;\nfn main() : void {  }";
    let doc = doc_with(src);
    let items = completion::items(&doc, Position::new(1, 18), false);
    let hashmap = items
        .iter()
        .find(|i| i.label == "HashMap")
        .expect("HashMap proposed");
    assert!(
        hashmap.additional_text_edits.is_none(),
        "no duplicate import when HashMap is already in scope"
    );
}

#[test]
fn bare_context_includes_in_scope_locals_and_params() {
    // Cursor inside a valid function body — its parameters and the
    // locals declared above the cursor must be proposed.
    let src =
        "fn add(left : i32, right : i32) : i32 {\n  let sum = left + right;\n  return sum;\n}\n";
    let doc = doc_with(src);
    // Line 2, column 2 → start of `return`, after `let sum = …;`.
    let items = completion::items(&doc, Position::new(2, 2), false);
    let ls = labels(&items);
    for want in ["left", "right", "sum"] {
        assert!(ls.contains(&want), "missing in-scope `{want}` in {:?}", ls);
    }
    let has_variable = items
        .iter()
        .any(|i| i.kind == Some(CompletionItemKind::VARIABLE));
    assert!(
        has_variable,
        "scope symbols must be VARIABLE kind: {:?}",
        ls
    );
}

#[test]
fn bare_context_falls_back_to_last_good_analysis() {
    // When the current report carries no analysis at all (the rare case
    // where the compilation unit can't be assembled into HIR), completion
    // must fall back to the last good analysis, which still knows
    // `helper`, instead of going blank.
    let path = "/tmp/scratch.axle";
    let good = analyze_once("fn helper() : void { }\n", path);
    let mut d = Document::new("fn helper() : void { broken", 2);
    d.last_good_analysis = good.analysis.clone();
    // Recovering lex/parse normally keeps a partial analysis even on a
    // broken edit; force the no-analysis state to drive the fallback path.
    let mut broken = analyze_once("fn helper() : void { broken", path);
    broken.analysis = None;
    d.report = Some(broken);
    let items = completion::items(&d, Position::new(0, 21), false);
    let ls = labels(&items);
    assert!(
        ls.contains(&"helper"),
        "user function from last-good analysis missing in {:?}",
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
    let items = completion::items(&doc, pos, false);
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
