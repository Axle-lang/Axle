//! Hover over a field / enum-variant declaration name surfaces its type
//! / discriminant.

use tower_lsp::lsp_types::{HoverContents, Position};

use axle_lsp::analysis::analyze_once;
use axle_lsp::document::Document;
use axle_lsp::hover;

fn doc_with(source: &str) -> Document {
    let mut d = Document::new(source, 1);
    d.report = Some(analyze_once(source, "/tmp/scratch.axle"));
    d
}

fn hover_text(doc: &Document, pos: Position) -> String {
    match hover::hover_at(doc, pos).expect("hover").contents {
        HoverContents::Markup(m) => m.value,
        other => panic!("expected markup hover, got {other:?}"),
    }
}

#[test]
fn hover_on_field_declaration_shows_type() {
    let src = "class Point { x : i32, y : i32 }";
    let doc = doc_with(src);
    // Cursor on the `x` field name.
    let col = src.find("x :").unwrap() as u32;
    let text = hover_text(&doc, Position::new(0, col));
    assert!(text.contains("*field*"), "field label missing: {text}");
    assert!(text.contains("i32"), "field type missing: {text}");
}

#[test]
fn hover_on_enum_variant_shows_discriminant() {
    let src = "enum Color { Red, Green, Blue }";
    let doc = doc_with(src);
    let col = src.find("Green").unwrap() as u32;
    let text = hover_text(&doc, Position::new(0, col));
    assert!(
        text.contains("*enum variant*"),
        "variant label missing: {text}"
    );
    // `Green` is the second variant — discriminant 1 by auto-increment.
    assert!(text.contains("= 1"), "variant discriminant missing: {text}");
}
