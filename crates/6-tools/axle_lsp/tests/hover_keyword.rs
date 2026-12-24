//! Hover over a keyword / operator surfaces its construct documentation.

use tower_lsp::lsp_types::{HoverContents, Position};

use axle_lsp::analysis::analyze_once;
use axle_lsp::document::Document;
use axle_lsp::hover;

fn doc_with(source: &str) -> Document {
    let mut d = Document::new(source, 1);
    d.report = Some(analyze_once(source, "/tmp/scratch.axle"));
    d
}

fn hover_text(doc: &Document, pos: Position) -> Option<String> {
    match hover::hover_at(doc, pos)?.contents {
        HoverContents::Markup(m) => Some(m.value),
        other => panic!("expected markup hover, got {other:?}"),
    }
}

#[test]
fn hover_on_defer_keyword_explains_it() {
    let src = "fn main() : void { defer cleanup(); }";
    let doc = doc_with(src);
    let col = src.find("defer").unwrap() as u32 + 1;
    let text = hover_text(&doc, Position::new(0, col)).expect("keyword hover");
    assert!(
        text.contains("enclosing block ends"),
        "defer doc missing: {text}"
    );
    assert!(
        text.contains("*keyword*"),
        "expected keyword category: {text}"
    );
}

#[test]
fn hover_on_null_coalesce_operator_explains_it() {
    // `a ?? b` in expression position. The `??` carries no HIR node, so it
    // only resolves through the keyword/operator fallback.
    let src = "fn pick(a : i32, b : i32) : i32 { return a ?? b; }";
    let doc = doc_with(src);
    let col = src.find("??").unwrap() as u32;
    let text = hover_text(&doc, Position::new(0, col)).expect("operator hover");
    assert!(text.contains("Null-coalescing"), "?? doc missing: {text}");
    assert!(
        text.contains("*operator*"),
        "expected operator category: {text}"
    );
}

/// A keyword spelled inside a block comment that spans lines is comment text:
/// lexing the cursor's line alone would read it as the keyword.
#[test]
fn hover_on_a_keyword_inside_a_multiline_block_comment_is_none() {
    let src = "/* first line\n   defer second line\n*/\nfn main() : void { }";
    let doc = doc_with(src);
    let col = "   defer".find("defer").unwrap() as u32 + 1;
    assert!(
        hover_text(&doc, Position::new(1, col)).is_none(),
        "a comment word must not produce a keyword hover"
    );
}

#[test]
fn hover_on_plain_whitespace_is_none() {
    let src = "fn main() : void { }";
    let doc = doc_with(src);
    // A space between tokens documents nothing.
    let col = src.find(") :").unwrap() as u32 + 1;
    assert!(
        hover_text(&doc, Position::new(0, col)).is_none(),
        "whitespace must not produce a keyword hover"
    );
}
