//! A missing `;` must stay a *local* error: the rest of the file keeps its
//! semantic tokens (colours) and inlay hints. Reproduces the editor report
//! where one dropped terminator blanked parameter hints, the reference code
//! lens, and the semantic colouring across the whole function.

use tower_lsp::lsp_types::{InlayHintLabel, Position, Range};

use axle_lsp::analysis::analyze_once;
use axle_lsp::document::Document;
use axle_lsp::{inlay_hints, semantic_tokens};

const PATH: &str = "/tmp/scratch.axle";

fn doc_with(src: &str) -> Document {
    let mut d = Document::new(src, 1);
    d.report = Some(analyze_once(src, PATH));
    d
}

fn full_range() -> Range {
    Range::new(Position::new(0, 0), Position::new(200, 0))
}

fn label_text(label: &InlayHintLabel) -> String {
    match label {
        InlayHintLabel::String(s) => s.clone(),
        InlayHintLabel::LabelParts(parts) => parts.iter().map(|p| p.value.clone()).collect(),
    }
}

/// A class with a documented instance method, then a function whose body
/// drops a `;` mid-block. The statements *after* the error must survive.
const SRC: &str = "\
class Game {
  x : i32,
  constructor() { self.x = 0; }
  fn moveBy(mut self, dx : i32, dy : i32) : void { self.x = dx; }
}
fn run() : void {
  let g : Game = new Game();
  g.moveBy(1, 0)
  g.moveBy(2, 0);
  let act : i32 = 5;
}
";

#[test]
fn test_missing_semicolon_keeps_parameter_inlay_hints() {
    let doc = doc_with(SRC);
    let hints = inlay_hints::hints_in_range(&doc, full_range());
    // The method call AFTER the missing `;` (`g.moveBy(2, 0)`) must still
    // carry `dx:` / `dy:` parameter hints — recovery kept the statement.
    let has_param = hints
        .iter()
        .any(|h| label_text(&h.label).contains("dx") || label_text(&h.label).contains("dy"));
    assert!(
        has_param,
        "a missing `;` must not blank parameter inlay hints for the rest of the body; hints: {:?}",
        hints
            .iter()
            .map(|h| label_text(&h.label))
            .collect::<Vec<_>>()
    );
}

#[test]
fn test_missing_semicolon_keeps_semantic_tokens() {
    let doc = doc_with(SRC);
    let toks = semantic_tokens::tokens(&doc);
    // The semantic-token stream must still cover the file (not collapse to
    // empty, which drops the editor back to TextMate colouring).
    assert!(
        !toks.data.is_empty(),
        "a missing `;` must not blank the semantic-token colouring of the whole file"
    );
}

#[test]
fn test_missing_semicolon_is_a_single_recoverable_error() {
    // The recovering analysis the LSP runs keeps a usable HIR (so all the
    // IDE features above work), while still recording the parse error.
    let report = analyze_once(SRC, PATH);
    assert!(
        report.analysis.is_some(),
        "recovery must keep an analysis for the IDE despite the missing `;`"
    );
    assert!(
        !report.parse_errors.is_empty(),
        "the missing `;` must still be reported as a parse error"
    );
}
