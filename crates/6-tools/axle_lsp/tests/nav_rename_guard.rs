//! Rename guards: the cursor must sit on a name, the resolved symbol must be
//! spelled as that name, every edited range must spell the old name, and the
//! occurrences a use can hide behind (struct-literal labels, function values,
//! lambda captures) must all be reached.

use tower_lsp::lsp_types::{Position, Url, WorkspaceEdit};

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

/// The editor position (line, UTF-16 column) of a byte offset.
fn position_at(src: &str, byte: usize) -> Position {
    let before = &src[..byte];
    let line = before.matches('\n').count() as u32;
    let line_start = before.rfind('\n').map_or(0, |i| i + 1);
    let column = src[line_start..byte].encode_utf16().count() as u32;
    Position::new(line, column)
}

/// The byte offset of an editor position.
fn byte_of(src: &str, pos: Position) -> usize {
    let line_start: usize = src
        .split_inclusive('\n')
        .take(pos.line as usize)
        .map(str::len)
        .sum();
    let mut units = 0u32;
    let mut offset = line_start;
    for ch in src[line_start..].chars() {
        if units >= pos.character {
            break;
        }
        units += ch.len_utf16() as u32;
        offset += ch.len_utf8();
    }
    offset
}

/// The text under every edit of `edit`.
fn covered_texts(src: &str, edit: &WorkspaceEdit) -> Vec<String> {
    let changes = edit.changes.clone().expect("changes");
    changes
        .into_values()
        .flatten()
        .map(|e| src[byte_of(src, e.range.start)..byte_of(src, e.range.end)].to_string())
        .collect()
}

fn rename_at(src: &str, cursor: usize, new_name: &str) -> Result<WorkspaceEdit, String> {
    let doc = doc_with(src);
    match rename::rename(&doc, &uri(), position_at(src, cursor), new_name) {
        Ok(Some(edit)) => Ok(edit),
        Ok(None) => Err("no edit".to_string()),
        Err(e) => Err(e.message.to_string()),
    }
}

const NAME_CURSOR: usize = 1;

#[test]
fn test_rename_cursor_inside_a_comment_is_refused() {
    let src = "fn foo(a : i32, b : i32) : i32 {\n    return a;\n}\nfn main() : i32 {\n    return foo(1, /* bar */ 2);\n}\n";
    let cursor = src.find("bar").unwrap() + NAME_CURSOR;
    let result = rename_at(src, cursor, "baz");
    assert!(result.is_err(), "a comment holds no symbol, got {result:?}");
}

#[test]
fn test_prepare_rename_cursor_inside_a_comment_offers_nothing() {
    let src = "fn foo(a : i32, b : i32) : i32 {\n    return a;\n}\nfn main() : i32 {\n    return foo(1, /* bar */ 2);\n}\n";
    let doc = doc_with(src);
    let cursor = src.find("bar").unwrap() + NAME_CURSOR;
    assert!(rename::prepare(&doc, position_at(src, cursor)).is_none());
}

#[test]
fn test_rename_word_inside_a_string_literal_does_not_rename_the_class() {
    let src = "class Point { x : i32 }\nfn main() : i32 {\n    let s : string = \"Point\";\n    return 0;\n}\n";
    let cursor = src.find("\"Point\"").unwrap() + 2;
    let result = rename_at(src, cursor, "Pt");
    assert!(
        result.is_err(),
        "a word inside a string is not the class, got {result:?}"
    );
}

#[test]
fn test_rename_local_whose_let_outruns_the_name_window_edits_only_the_name() {
    let filler = "a".repeat(300);
    let src = format!(
        "fn main() : i32 {{\n    let s = \"{filler}\";\n    let t = s;\n    return 0;\n}}\n"
    );
    let cursor = src.find("= s;").unwrap() + 2;
    let edit = rename_at(&src, cursor, "u").expect("a precise rename");
    let texts = covered_texts(&src, &edit);
    assert_eq!(texts.len(), 2, "declaration and use: {texts:?}");
    assert!(
        texts.iter().all(|t| t == "s"),
        "every edit must cover exactly `s`, got {texts:?}"
    );
}

/// A source whose method head sits inside the 512-byte window before the body,
/// with the window start landing inside a four-byte character.
fn method_source_with_cut_window() -> (String, usize) {
    for pad in 0..4usize {
        let src = format!(
            "class C {{\n    // {}{}\n    fn inc(self, n : i32) : i32 {{ return n + 1; }}\n}}\nfn main() : i32 {{\n    var c : C = new C();\n    return c.inc(1);\n}}\n",
            "\u{1F600}".repeat(200),
            "x".repeat(pad),
        );
        let body = src.find("{ return n + 1").unwrap();
        let cut_inside_a_character = (body - 513..=body - 511).all(|at| !src.is_char_boundary(at));
        if cut_inside_a_character {
            let call = src.find("c.inc(1)").unwrap() + 2;
            return (src, call);
        }
    }
    panic!("no padding puts the window start inside a character");
}

#[test]
fn test_rename_method_whose_head_window_cuts_a_character_edits_only_the_name() {
    let (src, cursor) = method_source_with_cut_window();
    let edit = rename_at(&src, cursor, "bump").expect("a precise rename");
    let texts = covered_texts(&src, &edit);
    assert_eq!(texts.len(), 2, "declaration and call: {texts:?}");
    assert!(
        texts.iter().all(|t| t == "inc"),
        "every edit must cover exactly `inc`, got {texts:?}"
    );
}

#[test]
fn test_rename_field_reaches_the_struct_literal_label() {
    let src = "struct Point {\n    x : i32;\n    y : i32;\n}\nfn main() : i32 {\n    let p : Point = Point { x: 1, y: 2 };\n    return p.x;\n}\n";
    let cursor = src.find("p.x;").unwrap() + 2;
    let edit = rename_at(src, cursor, "px").expect("a field rename");
    let texts = covered_texts(src, &edit);
    assert_eq!(texts.len(), 3, "declaration, label and access: {texts:?}");
    assert!(texts.iter().all(|t| t == "x"), "{texts:?}");
}

#[test]
fn test_rename_function_reaches_its_use_as_a_value() {
    let src = "fn scale(n : i32) : i32 {\n    return n * 2;\n}\nfn main() : i32 {\n    let f : (i32) => i32 = scale;\n    return f(1);\n}\n";
    let cursor = src.find("= scale;").unwrap() + 2;
    let edit = rename_at(src, cursor, "twice").expect("a function rename");
    let texts = covered_texts(src, &edit);
    assert_eq!(texts.len(), 2, "declaration and value use: {texts:?}");
    assert!(texts.iter().all(|t| t == "scale"), "{texts:?}");
}

#[test]
fn test_rename_local_reaches_the_use_captured_by_a_lambda() {
    let src = "fn main() : i32 {\n    let k : i32 = 3;\n    let add_k : (i32) => i32 = (x : i32) => x + k;\n    return k + add_k(1);\n}\n";
    let cursor = src.find("return k").unwrap() + 7;
    let edit = rename_at(src, cursor, "m").expect("a local rename");
    let texts = covered_texts(src, &edit);
    assert_eq!(texts.len(), 3, "declaration, capture and use: {texts:?}");
    assert!(texts.iter().all(|t| t == "k"), "{texts:?}");
}

#[test]
fn test_rename_onto_an_existing_local_is_refused() {
    let src =
        "fn main() : i32 {\n    let a : i32 = 1;\n    let b : i32 = 2;\n    return a + b;\n}\n";
    let cursor = src.find("return a").unwrap() + 7;
    let result = rename_at(src, cursor, "b");
    let message = result.expect_err("`b` is already a local of `main`");
    assert!(message.contains("already declared"), "{message}");
}

#[test]
fn test_rename_to_a_free_name_still_succeeds() {
    let src =
        "fn main() : i32 {\n    let a : i32 = 1;\n    let b : i32 = 2;\n    return a + b;\n}\n";
    let cursor = src.find("return a").unwrap() + 7;
    let edit = rename_at(src, cursor, "c").expect("`c` is free");
    let texts = covered_texts(src, &edit);
    assert_eq!(texts, vec!["a".to_string(), "a".to_string()]);
}
