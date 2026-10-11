//! Type and method rename precision.
//!
//! A type rename rewrites the declaration head, every `new T()` site, and
//! every `: T` annotation — each edit covering exactly the type identifier.
//! A method rename rewrites only the call sites of *that* `(class, method)`
//! pair, never a same-named method on a sibling class.

use tower_lsp::lsp_types::{Position, Url};

use axle_lsp::analysis::analyze_once;
use axle_lsp::document::Document;
use axle_lsp::rename;

fn doc_with(source: &str) -> Document {
    let mut d = Document::new(source, 1);
    d.report = Some(analyze_once(source, "/tmp/scratch.axle"));
    d
}

fn uri() -> Url {
    Url::parse("file:///tmp/scratch.axle").unwrap()
}

/// Every edit's covered text across the whole workspace edit.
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

const TYPE_SRC: &str = "class C { val : i32 }\n\
                        fn make() : C {\n\
                        return new C();\n\
                        }\n\
                        fn main() : i32 {\n\
                        let mut c : C = new C();\n\
                        let cc : C = make();\n\
                        return c.val;\n\
                        }\n";

#[test]
fn test_type_rename_rewrites_declaration_annotations_and_new_sites() {
    let doc = doc_with(TYPE_SRC);
    // Trigger from the `new C()` site in `main`.
    let line = 5u32;
    let new_at = TYPE_SRC.lines().nth(5).unwrap().find("new C").unwrap() as u32 + 4;
    let texts = edit_texts(TYPE_SRC, &doc, line, new_at, "Cell");
    assert!(!texts.is_empty(), "expected type-rename edits");
    for t in &texts {
        assert_eq!(t, "C", "every type edit must cover exactly `C`, got {t:?}");
    }
    // Declaration + two `new C()` + at least one `: C` annotation: a rename
    // that only caught the usage sites would miss the annotations.
    assert!(
        texts.len() >= 4,
        "type rename should reach the declaration, `new` sites, and annotations: {texts:?}"
    );
}

#[test]
fn test_type_rename_invalid_name_is_refused() {
    let doc = doc_with(TYPE_SRC);
    let line = 5u32;
    let new_at = TYPE_SRC.lines().nth(5).unwrap().find("new C").unwrap() as u32 + 4;
    // `class` is a reserved keyword — the rename must be refused, not applied.
    let err = rename::rename(&doc, &uri(), Position::new(line, new_at), "class");
    assert!(err.is_err(), "renaming to a keyword must be refused");
}

const METHOD_SRC: &str = "class C {\n\
                          fn inc() : i32 { return 1; }\n\
                          }\n\
                          class D {\n\
                          fn inc() : i32 { return 2; }\n\
                          }\n\
                          fn main() : i32 {\n\
                          let mut c : C = new C();\n\
                          let d : D = new D();\n\
                          return c.inc() + d.inc();\n\
                          }\n";

#[test]
fn test_method_rename_touches_only_the_targeted_class_method() {
    let doc = doc_with(METHOD_SRC);
    // `c.inc()` on the last line — rename C::inc, not D::inc.
    let line = 9u32;
    let call_col = METHOD_SRC.lines().nth(9).unwrap().find("inc(").unwrap() as u32;
    let texts = edit_texts(METHOD_SRC, &doc, line, call_col, "bump");
    assert!(!texts.is_empty(), "expected method-rename edits");
    for t in &texts {
        assert_eq!(t, "inc", "method edit must cover exactly `inc`, got {t:?}");
    }
    // Exactly the C::inc declaration + the single `c.inc()` call: D::inc's
    // declaration and `d.inc()` call must be untouched.
    assert_eq!(
        texts.len(),
        2,
        "only C::inc's declaration + call should be edited: {texts:?}"
    );
}
