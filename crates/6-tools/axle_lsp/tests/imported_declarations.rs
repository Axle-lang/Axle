//! A stdlib declaration a file imports is not one the file wrote.
//!
//! Sema adds each imported function, type and constant to the program and
//! places it at the `use` or the call that reached it. No editor feature may
//! take that place for a declaration: no lint, outline entry or workspace symbol.

use dashmap::DashMap;
use tower_lsp::lsp_types::Url;

use axle_lsp::analysis::analyze_once;
use axle_lsp::document::Document;
use axle_lsp::{diagnostics, document_symbols, workspace_symbols};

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

#[test]
fn test_imports_the_fixture_is_analysed_without_error() {
    let report = analyze_once(IMPORTING, PATH);
    assert!(report.is_clean(), "{:?}", report.semantic_errors);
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
