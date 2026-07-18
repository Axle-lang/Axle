//! Smoke tests — verify the analysis pipeline reaches sema,
//! and that the embedded stdlib metadata deserialises.

use axle_lsp::analysis::analyze_once;
use axle_lsp::stdlib::stdlib;

#[test]
fn stdlib_metadata_loads() {
    // First call deserialises; second returns the cached blob.
    let _m1 = stdlib();
    let _m2 = stdlib();
}

#[test]
fn analyze_once_on_empty_source_reaches_sema() {
    let report = analyze_once("", "scratch.axle");
    assert!(report.is_clean(), "expected no errors, got {:?}", report);
    assert!(report.analysis.is_some());
}

#[test]
fn analyze_once_on_syntax_error_returns_parse_errors() {
    let report = analyze_once("fn main() : void { ", "scratch.axle");
    assert!(
        !report.parse_errors.is_empty() || !report.lex_errors.is_empty(),
        "expected parse/lex errors, got clean report"
    );
    // Recovering lex/parse keeps the partial AST flowing to sema, so the
    // report still carries an `analysis` (the recovered HIR) for IDE
    // queries; the parse errors are reported alongside it, not in place
    // of it.
    assert!(report.analysis.is_some());
}

#[test]
fn analyze_once_exposes_hir_and_span_index_when_clean() {
    let src = "fn main() : void { let x = 42; }";
    let report = analyze_once(src, "scratch.axle");
    assert!(report.is_clean());
    let analysis = report.analysis.expect("clean report must carry analysis");
    assert!(!analysis.hir.functions.is_empty(), "main should be present");
    assert!(
        !analysis.span_index.is_empty(),
        "span index should record at least one expression"
    );
}
