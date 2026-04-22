//! L.0 smoke test — verifies the analysis pipeline reaches sema for a
//! trivial source and that `stdlib()` deserialises without panicking.

use axle_lsp::analysis::{analyze_once, AnalysisOutcome};
use axle_lsp::stdlib::stdlib;

#[test]
fn stdlib_metadata_loads() {
    // Second call returns the cached value; first call is the one that
    // would panic on a corrupt binary.
    let _m1 = stdlib();
    let _m2 = stdlib();
}

#[test]
fn analyze_once_on_empty_source_reaches_sema() {
    let (_src_id, outcome) = analyze_once("", "scratch.axle");
    match outcome {
        AnalysisOutcome::Ok(_) => {}
        AnalysisOutcome::LexErrors(e) => panic!("unexpected lex errors: {:?}", e),
        AnalysisOutcome::ParseErrors(e) => panic!("unexpected parse errors: {:?}", e),
        AnalysisOutcome::SemanticErrors(e) => panic!("unexpected sema errors: {:?}", e),
    }
}

#[test]
fn analyze_once_on_syntax_error_returns_parse_errors() {
    // Missing closing brace — parser should bail.
    let (_src_id, outcome) = analyze_once("fn main() : void { ", "scratch.axle");
    assert!(matches!(
        outcome,
        AnalysisOutcome::ParseErrors(_) | AnalysisOutcome::LexErrors(_)
    ));
}
