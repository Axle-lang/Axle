//! Rename / references precision: edits must cover exactly the
//! identifier, never the `fn` keyword (declaration) or the surrounding
//! `f(args)` call (use site). Methods are renameable too.

use tower_lsp::lsp_types::{Position, Url};

use axle_lsp::analysis::analyze_once;
use axle_lsp::document::Document;
use axle_lsp::{references, rename};

fn doc_with(source: &str) -> Document {
    let mut d = Document::new(source, 1);
    d.report = Some(analyze_once(source, "/tmp/scratch.axle"));
    d
}

fn uri() -> Url {
    Url::parse("file:///tmp/scratch.axle").unwrap()
}

/// Every edit's covered text, across all files in the workspace edit.
fn edit_texts(src: &str, doc: &Document, line: u32, col: u32, new: &str) -> Vec<String> {
    let we = rename::rename(doc, &uri(), Position::new(line, col), new)
        .expect("no structured error")
        .expect("a workspace edit");
    let mut out = Vec::new();
    for edits in we.changes.unwrap().into_values() {
        for e in edits {
            let line_txt = src.lines().nth(e.range.start.line as usize).unwrap_or("");
            out.push(
                line_txt
                    .chars()
                    .skip(e.range.start.character as usize)
                    .take((e.range.end.character - e.range.start.character) as usize)
                    .collect(),
            );
        }
    }
    out
}

#[test]
fn test_function_rename_edits_cover_only_the_identifier() {
    let src = "fn foo() : i32 { return 1; }\nfn main() : i32 { return foo(); }\n";
    let doc = doc_with(src);
    let call_col = src.lines().nth(1).unwrap().find("foo(").unwrap() as u32;
    let texts = edit_texts(src, &doc, 1, call_col, "bar");
    assert!(!texts.is_empty(), "expected edits");
    for t in &texts {
        assert_eq!(
            t, "foo",
            "edit must cover exactly `foo`, got {t:?} in {texts:?}"
        );
    }
    // Declaration + the one call site = 2 edits.
    assert_eq!(
        texts.len(),
        2,
        "decl + call should both be edited: {texts:?}"
    );
}

#[test]
fn test_method_rename_and_references() {
    let src = "class C {\n    fn inc(self, n : i32) : i32 { return n + 1; }\n}\nfn main() : i32 {\n    var c : C = new C();\n    return c.inc(1);\n}\n";
    let doc = doc_with(src);
    let call_line = 5u32;
    let call_col = src.lines().nth(5).unwrap().find("inc(").unwrap() as u32;

    // References include the declaration + the call site.
    let refs = references::references_at(&doc, &uri(), Position::new(call_line, call_col), true)
        .expect("references");
    assert!(
        refs.len() >= 2,
        "method references should include declaration + call: {refs:?}"
    );

    // Rename rewrites exactly `inc` at each site.
    let texts = edit_texts(src, &doc, call_line, call_col, "bump");
    assert!(!texts.is_empty(), "expected method-rename edits");
    for t in &texts {
        assert_eq!(t, "inc", "method edit must cover exactly `inc`, got {t:?}");
    }
}

#[test]
fn test_local_rename_declaration_is_precise() {
    let src = "fn main() : i32 {\n    let y : i32 = 1;\n    return y;\n}\n";
    let doc = doc_with(src);
    let use_col = src.lines().nth(2).unwrap().find('y').unwrap() as u32;
    let texts = edit_texts(src, &doc, 2, use_col, "z");
    assert!(!texts.is_empty(), "expected local-rename edits");
    for t in &texts {
        assert_eq!(
            t, "y",
            "local edit must cover exactly `y`, got {t:?} in {texts:?}"
        );
    }
}
