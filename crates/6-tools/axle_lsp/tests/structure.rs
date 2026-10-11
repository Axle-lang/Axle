//! `foldingRange` + `selectionRange` handler tests.

use tower_lsp::lsp_types::Position;

use axle_lsp::analysis::analyze_once;
use axle_lsp::document::Document;
use axle_lsp::{folding, selection};

fn doc_with(source: &str) -> Document {
    let mut d = Document::new(source, 1);
    d.report = Some(analyze_once(source, "/tmp/scratch.axle"));
    d
}

#[test]
fn folding_ranges_cover_function_body() {
    let src = "fn main() : i32 {\n  let x = 1;\n  return x;\n}\n";
    let doc = doc_with(src);
    let folds = folding::folding_ranges(&doc);
    assert!(
        folds.iter().any(|f| f.start_line == 0 && f.end_line >= 2),
        "expected a multi-line fold over the function body, got {:?}",
        folds
    );
}

#[test]
fn selection_range_nests_outward() {
    // `a + b` over locals doesn't constant-fold, so the `a` read nests
    // inside the binary expression.
    let src = "fn main() : i32 { let mut a = 1; let mut b = 2; return a + b; }";
    let doc = doc_with(src);
    let col = src.rfind("a + b").unwrap() as u32;
    let ranges = selection::selection_ranges(&doc, &[Position::new(0, col)]);
    assert_eq!(ranges.len(), 1, "one selection chain per position");
    assert!(
        ranges[0].parent.is_some(),
        "the innermost range should expand to an enclosing range"
    );
}
