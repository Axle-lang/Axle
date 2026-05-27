//! Handler-level integration tests.
//!
//! Instead of spinning a full tower-lsp server with a mock stdio
//! pipe (which demands a whole JSON-RPC harness), these tests poke
//! the pure handler functions with a manually-constructed
//! [`Document`] and assert on the resulting LSP values. All the
//! hard work lives below the `async fn` boundary anyway — the
//! outer dispatcher is only a 10-line router per method.

use axle_lsp::analysis::analyze_once;
use axle_lsp::document::Document;
use axle_lsp::{completion, document_symbols, goto, hover};
use tower_lsp::lsp_types::{Position, Url};

const URI: &str = "file:///tmp/scratch.axle";

fn doc_with(source: &str) -> Document {
    let mut d = Document::new(source, 1);
    d.report = Some(analyze_once(source, "/tmp/scratch.axle"));
    d
}

fn uri() -> Url {
    URI.parse().unwrap()
}

#[test]
fn hover_on_int_literal_shows_i32() {
    let doc = doc_with("fn main() : void { let x = 42; }");
    // "42" starts at byte 27 → the `4`. Cursor on the `2`.
    let pos = Position::new(0, 28);
    let h = hover::hover_at(&doc, pos).expect("hover on int literal must return a payload");
    let text = match h.contents {
        tower_lsp::lsp_types::HoverContents::Markup(m) => m.value,
        other => panic!("expected Markup contents, got {:?}", other),
    };
    assert!(
        text.contains("i32"),
        "hover should mention i32, got:\n{}",
        text
    );
    assert!(text.contains("integer literal"));
}

#[test]
fn hover_returns_none_outside_any_node() {
    let doc = doc_with("fn main() : void { }");
    // Position well past end of file.
    let pos = Position::new(100, 0);
    assert!(hover::hover_at(&doc, pos).is_none());
}

#[test]
fn goto_definition_on_local_resolves_to_declaration() {
    // The second `x` (reference in `x + 1`) should navigate to the
    // first `x` (declaration).
    let src = "fn main() : i32 { let x = 1; return x + 0; }";
    let doc = doc_with(src);
    // "return x + 0" — the `x` sits at byte 36.
    let loc = goto::definition_at(&doc, &uri(), Position::new(0, 36));
    assert!(loc.is_some(), "expected a location for the local reference");
    let loc = loc.unwrap();
    // The declaration `let x = 1` has `x` starting at byte 22; line 0.
    assert_eq!(loc.range.start.line, 0);
}

#[test]
fn document_symbols_lists_top_level_function() {
    let doc = doc_with("fn helper() : void { } fn main() : void { helper(); }");
    let syms = document_symbols::symbols(&doc);
    let names: Vec<_> = syms.iter().map(|s| s.name.as_str()).collect();
    assert!(names.contains(&"main"), "missing main in {:?}", names);
    assert!(names.contains(&"helper"), "missing helper in {:?}", names);
}

#[test]
fn completion_includes_keywords_and_stdlib_and_user_symbols() {
    use tower_lsp::lsp_types::Position;
    let doc = doc_with("fn my_helper() : void { }");
    // Bare-identifier context: cursor on line 0 col 0 → empty
    // prefix, no `.`/`::`, so the handler returns keywords +
    // snippets + user fns + stdlib free fns / types / classes.
    let items = completion::items(&doc, Position::new(0, 0));
    let labels: Vec<_> = items.iter().map(|i| i.label.as_str()).collect();
    assert!(labels.contains(&"fn"), "missing keyword `fn`");
    assert!(labels.contains(&"let"), "missing keyword `let`");
    assert!(labels.contains(&"my_helper"), "missing user symbol");
    // Stdlib classes are surfaced as their bare names — `ArrayList`,
    // `Console`, etc. The mangled `ArrayList.new` form is now reached
    // only through member completion on a receiver of that type.
    assert!(
        labels.iter().any(|l| *l == "Console" || *l == "ArrayList"),
        "expected a stdlib class label in {:?}",
        labels
    );
}

#[test]
fn document_with_sema_error_still_publishes_the_report() {
    // `undefined_var` is unbound → E0002.
    let src = "fn main() : void { let x = undefined_var; }";
    let doc = doc_with(src);
    let report = doc.report.as_ref().unwrap();
    assert!(!report.is_clean());
    assert!(
        !report.semantic_errors.is_empty(),
        "expected semantic errors"
    );
}

#[test]
fn diagnostics_carry_a_source_range() {
    let src = "fn main() : void { let x = undefined_var; }";
    let doc = doc_with(src);
    let diags = axle_lsp::diagnostics::collect(doc.report.as_ref().unwrap());
    assert!(!diags.is_empty());
    // Range must lie inside line 0 (the single-line source).
    assert_eq!(diags[0].range.start.line, 0);
    assert!(diags[0].range.end.character > diags[0].range.start.character);
}
