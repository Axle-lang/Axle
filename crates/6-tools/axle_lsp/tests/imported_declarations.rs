//! A stdlib declaration a file imports is not one the file wrote.
//!
//! Sema adds each imported function, type and constant to the program and
//! places it at the `use` or the call that reached it. No editor feature may
//! take that place for a declaration: no lens, lint, outline entry, workspace
//! symbol or hover on a parameter the author never sees.

use dashmap::DashMap;
use tower_lsp::lsp_types::{HoverContents, Position, Url};

use axle_lsp::analysis::analyze_once;
use axle_lsp::document::Document;
use axle_lsp::{code_lens, diagnostics, document_symbols, hover, workspace_symbols};

const PATH: &str = "/tmp/scratch.axle";

/// Imports a function, a class, an enum-free struct module and calls a method
/// that lowers to an internal stdlib function (`byteAt`).
const IMPORTING: &str = r#"use std::ffi::panicMsg;
use std::collections::ArrayList;

extern "C" fn ticks(scale : i32) : i64;

fn first(text : string) : i32 {
    return text.byteAt(0);
}

fn main() : i32 {
    let xs = new ArrayList<i32>();
    xs.add(first("a"));
    if (xs.size() == 9) { panicMsg("nine"); }
    return 0;
}
"#;

fn doc_with(source: &str) -> Document {
    let mut doc = Document::new(source, 1);
    doc.report = Some(analyze_once(source, PATH));
    doc
}

fn uri() -> Url {
    Url::parse("file:///tmp/scratch.axle").expect("a file URL")
}

/// The line `needle` first appears on.
fn line_of(needle: &str) -> u32 {
    let line = IMPORTING
        .lines()
        .position(|line| line.contains(needle))
        .expect("the needle is in the source");
    u32::try_from(line).expect("a short source")
}

#[test]
fn test_imports_the_fixture_is_analysed_without_error() {
    let report = analyze_once(IMPORTING, PATH);
    assert!(report.is_clean(), "{:?}", report.semantic_errors);
}

#[test]
fn test_code_lens_sits_on_written_declarations_only() {
    let doc = doc_with(IMPORTING);
    let mut lines: Vec<u32> = code_lens::code_lens(&doc, &uri())
        .iter()
        .map(|lens| lens.range.start.line)
        .collect();
    lines.sort_unstable();
    assert_eq!(
        lines,
        [line_of("fn ticks"), line_of("fn first"), line_of("fn main")]
    );
}

#[test]
fn test_lints_an_imported_functions_parameters_are_not_reported() {
    let report = analyze_once(IMPORTING, PATH);
    let unused: Vec<String> = diagnostics::collect_for_source(&report, report.source_id)
        .into_iter()
        .map(|diagnostic| diagnostic.message)
        .collect();
    assert!(
        !unused
            .iter()
            .any(|m| m.contains("`s`") || m.contains("`i`")),
        "the parameters of `byteAt`'s native are the stdlib's: {unused:?}"
    );
}

#[test]
fn test_outline_lists_written_declarations_only() {
    let doc = doc_with(IMPORTING);
    let mut names: Vec<String> = document_symbols::symbols(&doc)
        .into_iter()
        .map(|symbol| symbol.name)
        .collect();
    names.sort_unstable();
    assert_eq!(names, ["first", "main", "ticks"]);
}

#[test]
fn test_workspace_symbols_leave_imports_out() {
    let documents = DashMap::new();
    documents.insert(uri(), doc_with(IMPORTING));
    assert!(workspace_symbols::search(&documents, "panicMsg").is_empty());
    assert!(workspace_symbols::search(&documents, "ArrayList").is_empty());
    assert_eq!(workspace_symbols::search(&documents, "first").len(), 1);
}

#[test]
fn test_hover_a_method_call_never_shows_an_imported_parameter() {
    let doc = doc_with(IMPORTING);
    let line = line_of("byteAt");
    let text = IMPORTING.lines().nth(line as usize).expect("the line");
    for character in 0..u32::try_from(text.len()).expect("a short line") {
        let Some(hover) = hover::hover_at(&doc, Position::new(line, character)) else {
            continue;
        };
        let HoverContents::Markup(markup) = hover.contents else {
            panic!("hover answers markdown");
        };
        assert!(
            !markup.value.contains("parameter") || markup.value.contains("string"),
            "column {character}: {}",
            markup.value
        );
    }
}
