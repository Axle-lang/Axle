//! `hover::kinds::describe_kind` — the role line shown under a hover's
//! type fence (`*arithmetic expression*`, `*index expression*`, …).
//!
//! Each test positions the cursor precisely on the boundary that resolves
//! `SpanIndex::smallest_enclosing` to the exact HIR node under test
//! (never a narrower child, never the enclosing statement), so the
//! assertion is pinned to one `HirExprKind` arm of `describe_kind`.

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
fn test_hover_on_operator_shows_arithmetic_expression_role() {
    // Cursor exactly on the `+` operator: neither operand's (narrower)
    // span covers that byte, so `smallest_enclosing` must resolve to the
    // whole `ArithBinary` node, not `count` or `other`.
    let src = "fn main() : i32 { let count = 5; let other = 2; return count + other; }";
    let doc = doc_with(src);
    let plus = src.find(" + ").unwrap() as u32 + 1;
    let text = hover_text(&doc, Position::new(0, plus));
    assert_eq!(text, "```axle\ni32\n```\n\n*arithmetic expression*");
}

#[test]
fn test_hover_on_local_identifier_shows_local_binding_not_arithmetic() {
    // Cursor at the very start of `count + other`: `count`'s span and the
    // enclosing `ArithBinary`'s span both start there, but `count`'s is
    // strictly narrower, so it wins. This also locks the `for_lsp()`
    // invariant that `inline_trivial` stays off in the LSP pipeline: were
    // trivial locals inlined, `count` would fold into a bare `IntLiteral`
    // and this Local node — along with its role line — would vanish.
    let src = "fn main() : i32 { let count = 5; let other = 2; return count + other; }";
    let doc = doc_with(src);
    let start = src.find("count + other").unwrap() as u32;
    let text = hover_text(&doc, Position::new(0, start));
    assert!(
        text.contains("*local binding*"),
        "expected the Local role line, got: {text}"
    );
    assert!(
        !text.contains("*arithmetic expression*"),
        "the narrower Local node must win over the enclosing binary expr: {text}"
    );
}

#[test]
fn test_hover_on_index_bracket_shows_index_expression_role() {
    // Cursor on the `[` of `arr[0]`: that byte belongs to the `Index` node
    // but to neither the receiver (`arr`) nor the subscript (`0`) child.
    let src = "fn main() : i32 { let arr = [1, 2, 3]; return arr[0]; }";
    let doc = doc_with(src);
    let bracket = src.rfind('[').unwrap() as u32;
    let text = hover_text(&doc, Position::new(0, bracket));
    assert_eq!(text, "```axle\ni32\n```\n\n*index expression*");
}

#[test]
fn test_hover_on_new_keyword_shows_stack_allocation_role() {
    // `own`-mode `new Point(...)` lowers to a `StackAlloc` wrapper; the
    // cursor on the `new` keyword sits before the nested constructor call's
    // own span begins, so only the wrapper's span covers it.
    let src = "class Point { x : i32, y : i32, constructor(x : i32, y : i32) { self.x = x; self.y = y; } }\n\
               fn main() : void { let mut p = new Point(1, 2); }\n";
    let doc = doc_with(src);
    let idx = src.find("new Point(1, 2)").unwrap();
    let prefix = &src[..idx];
    let line = prefix.matches('\n').count() as u32;
    let col = prefix.rsplit('\n').next().unwrap().chars().count() as u32;
    let text = hover_text(&doc, Position::new(line, col));
    assert_eq!(text, "```axle\nPoint*\n```\n\n*stack allocation*");
}
