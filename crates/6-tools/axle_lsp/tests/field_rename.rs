//! Field references / rename: a `recv.field` access resolves to the field
//! and rename rewrites every occurrence plus the declaration, each edit
//! covering exactly the field identifier.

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

const SRC: &str =
    "class C { val : i32 }\nfn main() : i32 {\n    let mut c : C = new C();\n    return c.val;\n}\n";

#[test]
fn test_field_references_include_declaration_and_access() {
    let doc = doc_with(SRC);
    let line = 3u32;
    let col = SRC.lines().nth(3).unwrap().find("val").unwrap() as u32;
    let refs = references::references_at(&doc, &uri(), Position::new(line, col), true)
        .expect("field references");
    assert!(
        refs.len() >= 2,
        "field references should include the declaration + the access: {refs:?}"
    );
}

#[test]
fn test_field_rename_edits_cover_only_the_identifier() {
    let doc = doc_with(SRC);
    let line = 3u32;
    let col = SRC.lines().nth(3).unwrap().find("val").unwrap() as u32;
    let we = rename::rename(&doc, &uri(), Position::new(line, col), "value")
        .expect("no structured error")
        .expect("a workspace edit");
    let mut count = 0;
    for edits in we.changes.unwrap().into_values() {
        for e in edits {
            let line_txt = SRC.lines().nth(e.range.start.line as usize).unwrap_or("");
            let covered: String = line_txt
                .chars()
                .skip(e.range.start.character as usize)
                .take((e.range.end.character - e.range.start.character) as usize)
                .collect();
            assert_eq!(covered, "val", "field edit must cover exactly `val`");
            count += 1;
        }
    }
    assert!(count >= 2, "declaration + access should both be edited");
}

#[test]
fn test_field_rename_leaves_unrelated_same_named_local_untouched() {
    // A local also named `val` must not be rewritten when the field `val`
    // is renamed — the field target keys on `(origin, index)`, a local read
    // is a different HIR shape entirely.
    let src = "class C { val : i32 }\n\
               fn main() : i32 {\n\
               let val : i32 = 7;\n\
               let mut c : C = new C();\n\
               return c.val + val;\n\
               }\n";
    let doc = doc_with(src);
    let line = 4u32;
    let col = src.lines().nth(4).unwrap().find("val").unwrap() as u32; // `c.val`
    let we = rename::rename(&doc, &uri(), Position::new(line, col + 2), "value")
        .expect("no structured error")
        .expect("a workspace edit");
    // Every edit must land on the `class C { val … }` declaration or a `.val`
    // access — never on the `let val` local binding (line 2) or its read.
    for edits in we.changes.unwrap().into_values() {
        for e in edits {
            let on_local_decl = e.range.start.line == 2;
            assert!(!on_local_decl, "must not edit the unrelated local `val`");
        }
    }
}
