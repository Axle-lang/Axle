//! Renaming through a shorthand struct initialiser `Vec3 { x, y }`, where the
//! field label and the value binding are one token: renaming either half must
//! keep the other half's name, so the edit splits the token into `label: value`.

use tower_lsp::lsp_types::{Position, TextEdit, Url};

use axle_lsp::analysis::analyze_once;
use axle_lsp::document::Document;
use axle_lsp::rename;

const SOURCE: &str = "struct Vec3 {\n    x : f64;\n    y : f64;\n}\n\
fn sum(v : Vec3) : f64 { return v.x + v.y; }\n\
fn main() : i32 {\n    let x = 1.0;\n    let y = 2.0;\n    let v = Vec3 { x, y };\n    if (sum(v) != 3.0) { return 1; }\n    return 0;\n}\n";

fn doc_with(source: &str) -> Document {
    let mut d = Document::new(source, 1);
    d.report = Some(analyze_once(source, "/tmp/scratch.axle"));
    d
}

fn uri() -> Url {
    Url::parse("file:///tmp/scratch.axle").unwrap()
}

/// The byte offset of `(line, character)` in an ASCII-only text.
fn offset_of(text: &str, position: Position) -> usize {
    let line_start: usize = text
        .split_inclusive('\n')
        .take(position.line as usize)
        .map(str::len)
        .sum();
    line_start + position.character as usize
}

fn apply(text: &str, mut edits: Vec<TextEdit>) -> String {
    edits.sort_by_key(|e| (e.range.start.line, e.range.start.character));
    let mut out = text.to_string();
    for e in edits.into_iter().rev() {
        out.replace_range(
            offset_of(text, e.range.start)..offset_of(text, e.range.end),
            &e.new_text,
        );
    }
    out
}

/// The text after renaming the identifier at the first `needle` of `line`
/// (`inner` bytes into the needle) to `new`.
fn renamed(line: u32, needle: &str, inner: usize, new: &str) -> String {
    let doc = doc_with(SOURCE);
    let col = SOURCE
        .lines()
        .nth(line as usize)
        .unwrap()
        .find(needle)
        .unwrap()
        + inner;
    let edit = rename::rename(&doc, &uri(), Position::new(line, col as u32), new)
        .expect("no structured error")
        .expect("a workspace edit");
    let edits: Vec<TextEdit> = edit.changes.unwrap().into_values().flatten().collect();
    apply(SOURCE, edits)
}

#[test]
fn test_rename_field_through_shorthand_keeps_the_binding() {
    // Cursor on `v.x` in `sum`: the field is renamed, the local `x` is not.
    let after = renamed(4, "v.x", 2, "px");
    assert!(
        after.contains("Vec3 { px: x, y }"),
        "the shorthand must split into `px: x`:\n{after}"
    );
    assert!(after.contains("let x = 1.0;"), "the local stays:\n{after}");
    assert!(after.contains("v.px + v.y"), "the access follows:\n{after}");
}

#[test]
fn test_rename_local_through_shorthand_keeps_the_field() {
    // Cursor on the shorthand `x` itself: the binding is renamed, the field is not.
    let after = renamed(8, "Vec3 { x", 7, "px");
    assert!(
        after.contains("Vec3 { x: px, y }"),
        "the shorthand must split into `x: px`:\n{after}"
    );
    assert!(
        after.contains("let px = 1.0;"),
        "the local follows:\n{after}"
    );
    assert!(after.contains("x : f64;"), "the field stays:\n{after}");
}

#[test]
fn test_rename_local_in_long_form_init_stays_a_plain_replacement() {
    let source = SOURCE.replace("Vec3 { x, y }", "Vec3 { x: x, y }");
    let doc = doc_with(&source);
    let col = source.lines().nth(8).unwrap().find("x: x").unwrap() + 3;
    let edit = rename::rename(&doc, &uri(), Position::new(8, col as u32), "px")
        .expect("no structured error")
        .expect("a workspace edit");
    let edits: Vec<TextEdit> = edit.changes.unwrap().into_values().flatten().collect();
    let after = apply(&source, edits);
    assert!(after.contains("Vec3 { x: px, y }"), "{after}");
}
