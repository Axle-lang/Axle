//! Hover on a call argument surfaces what the callee expects in that
//! slot — the parameter's `name: Type` and its `@param` description.
//! A literal argument is replaced by the parameter block; a richer
//! argument keeps its own hover and appends it. A bare literal outside a
//! call produces no hover at all.

use tower_lsp::lsp_types::{HoverContents, Position};

use axle_lsp::analysis::analyze_once;
use axle_lsp::document::Document;
use axle_lsp::hover;

fn doc_with(source: &str) -> Document {
    let mut d = Document::new(source, 1);
    d.report = Some(analyze_once(source, "/tmp/scratch.axle"));
    d
}

/// Line/column of `needle` (plus `within` bytes into it) in `src`.
fn pos_of(src: &str, needle: &str, within: usize) -> Position {
    let idx = src.find(needle).expect("needle present") + within;
    let prefix = &src[..idx];
    let line = prefix.matches('\n').count() as u32;
    let col = (idx - prefix.rfind('\n').map(|n| n + 1).unwrap_or(0)) as u32;
    Position::new(line, col)
}

fn hover_text(doc: &Document, pos: Position) -> String {
    match hover::hover_at(doc, pos).expect("hover").contents {
        HoverContents::Markup(m) => m.value,
        other => panic!("expected markup hover, got {:?}", other),
    }
}

#[test]
fn test_hover_literal_argument_shows_expected_parameter() {
    let src = "/** @param a the count */\n\
               fn f(a : i32) : void {}\n\
               fn main() : void { f(42); }";
    let doc = doc_with(src);
    // Cursor on the `4` of the literal argument `42`.
    let text = hover_text(&doc, pos_of(src, "f(42", 2));
    assert!(
        text.contains("a: i32"),
        "expected-parameter block should spell `a: i32`: {text}"
    );
    assert!(
        text.contains("the count"),
        "expected-parameter block should carry the @param body: {text}"
    );
    assert!(
        !text.contains("integer literal"),
        "the literal's own noise hover must be replaced, not shown: {text}"
    );
}

#[test]
fn test_hover_variable_argument_shows_value_and_expected_parameter() {
    let src = "/** @param a the count */\n\
               fn f(a : i32) : void {}\n\
               fn main() : void { let mut n : i32 = 5; f(n); }";
    let doc = doc_with(src);
    // Cursor on the `n` argument of `f(n)`.
    let text = hover_text(&doc, pos_of(src, "f(n)", 2));
    assert!(
        text.contains("local binding"),
        "a variable argument keeps its own value hover: {text}"
    );
    assert!(
        text.contains("a: i32") && text.contains("the count"),
        "the expected-parameter block should be appended for a variable argument: {text}"
    );
}

#[test]
fn test_hover_bare_literal_outside_call_returns_none() {
    let src = "fn main() : void { let x = 42; }";
    let doc = doc_with(src);
    // Cursor on the `2` of `42` — a bare literal, not an argument.
    assert!(
        hover::hover_at(&doc, pos_of(src, "42", 1)).is_none(),
        "a bare literal outside any call should produce no hover"
    );
}
