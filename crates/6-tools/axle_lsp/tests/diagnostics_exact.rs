//! `diagnostics::collect_for_source` — exact code/severity/range/message
//! per stage (lexer / parser / lint), on top of `diagnostics_meta.rs`'s
//! coverage of the sema-error path.

use tower_lsp::lsp_types::{DiagnosticSeverity, DiagnosticTag, NumberOrString, Position, Range};

use axle_lsp::analysis::analyze_once;
use axle_lsp::diagnostics::collect_for_source;
use axle_lsp::lints;

const PATH: &str = "/tmp/scratch.axle";

#[test]
fn test_lex_error_carries_lex_code_and_exact_range() {
    // Nothing closes the backtick: the error is on it, not on what it encloses.
    let src = "fn main() : void { `; }";
    let report = analyze_once(src, PATH);
    let diags = collect_for_source(&report, report.source_id);
    let lex = diags
        .iter()
        .find(|d| d.code == Some(NumberOrString::String("lex".to_string())))
        .expect("a lex-stage diagnostic");
    assert_eq!(lex.severity, Some(DiagnosticSeverity::ERROR));
    assert_eq!(lex.source.as_deref(), Some("axle"));
    assert_eq!(
        lex.range,
        Range::new(Position::new(0, 19), Position::new(0, 20))
    );
}

#[test]
fn test_parse_error_appends_hint_to_message() {
    // A missing `;` after a `let` carries a hint from the parser — the
    // diagnostic message must append it under a `hint:` line, not drop it.
    let src = "fn main() : void { let x = 1 }";
    let report = analyze_once(src, PATH);
    let diags = collect_for_source(&report, report.source_id);
    let parse = diags
        .iter()
        .find(|d| d.code == Some(NumberOrString::String("parse".to_string())))
        .expect("a parse-stage diagnostic");
    assert_eq!(parse.severity, Some(DiagnosticSeverity::ERROR));
    assert_eq!(
        parse.message,
        "expected `;` to end the statement\n  hint: add a `;` after the statement"
    );
}

#[test]
fn test_lint_diagnostic_carries_unused_code_and_unnecessary_tag() {
    // `collect_for_source` folds in the editor lints (unused / prefer-
    // const) alongside compiler-stage errors — this is the path an actual
    // `textDocument/publishDiagnostics` notification goes through, unlike
    // `lints::collect` which `lints.rs` already exercises directly.
    let src = "fn main() : i32 { let y = 1; return 0; }";
    let report = analyze_once(src, PATH);
    let diags = collect_for_source(&report, report.source_id);
    let lint = diags
        .iter()
        .find(|d| d.code == Some(NumberOrString::String(lints::UNUSED.to_string())))
        .expect("the unused-variable lint");
    assert_eq!(lint.severity, Some(DiagnosticSeverity::WARNING));
    assert_eq!(lint.source.as_deref(), Some("axle"));
    assert_eq!(
        lint.tags.as_deref(),
        Some([DiagnosticTag::UNNECESSARY].as_slice()),
        "an unused binding must carry the UNNECESSARY fade tag"
    );
    assert!(lint.message.contains("`y`"));
}

#[test]
fn test_clean_source_yields_no_diagnostics() {
    let src = "fn main() : i32 { return 0; }";
    let report = analyze_once(src, PATH);
    let diags = collect_for_source(&report, report.source_id);
    assert!(diags.is_empty(), "a clean, fully-used source: {diags:?}");
}
