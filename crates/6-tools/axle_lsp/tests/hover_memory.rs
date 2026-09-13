//! Hover surfaces the memory behaviour of a local / parameter.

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
        other => panic!("expected markup hover, got {:?}", other),
    }
}

#[test]
fn hover_reports_memory_for_immutable_local() {
    let src = "fn main() : i32 { let x = 1; return x + x; }";
    let doc = doc_with(src);
    let col = src.rfind("x + x").unwrap() as u32;
    let text = hover_text(&doc, Position::new(0, col));
    assert!(
        text.contains("Memory behaviour"),
        "missing memory section: {text}"
    );
    assert!(
        text.contains("never reassigned"),
        "an unmutated local should read as never reassigned: {text}"
    );
}

#[test]
fn hover_on_local_declaration_shows_type_and_memory() {
    let src = "fn main() : i32 { let count = 1; return count; }";
    let doc = doc_with(src);
    // Cursor on the `count` identifier in its `let` declaration.
    let col = (src.find("let count").unwrap() + 4) as u32;
    let text = hover_text(&doc, Position::new(0, col));
    assert!(
        text.contains("local binding"),
        "declaration hover should label the binding: {text}"
    );
    assert!(
        text.contains("Memory behaviour"),
        "declaration hover should show memory behaviour: {text}"
    );
}

#[test]
fn hover_reports_memory_for_mutated_local() {
    let src = "fn main() : i32 { let x = 1; x = 2; return x; }";
    let doc = doc_with(src);
    // Cursor on the `x` read in `return x`.
    let col = src.rfind("return x").unwrap() as u32 + "return ".len() as u32;
    let text = hover_text(&doc, Position::new(0, col));
    assert!(
        text.contains("reassigned in this function"),
        "a mutated local should read as reassigned: {text}"
    );
}
