//! STRONG reproduction of the editor report: in a MULTI-FILE project, a
//! missing `;` mid-function (plus a co-occurring wrong-argument call, like
//! the screenshot's `new Socket("")`) must NOT blank semantic colouring or
//! parameter inlay hints for the rest of the function. Mirrors the real
//! `analyze_project` path the editor runs (not single-file `analyze_once`).

use std::path::PathBuf;
use std::{env, fs, process};

use tower_lsp::lsp_types::{InlayHintLabel, Position, Range};

use axle_lsp::analysis::analyze_project;
use axle_lsp::document::Document;
use axle_lsp::{inlay_hints, semantic_tokens};
use axle_project::model::discover;

fn scratch_src(tag: &str) -> PathBuf {
    let dir = env::temp_dir()
        .join(format!("axle_lsp_semi_{}_{}", process::id(), tag))
        .join("src");
    fs::create_dir_all(&dir).expect("create scratch src");
    dir
}

const MAIN: &str = "\
use crate::world::util::noop;
class Game {
  x : i32,
  constructor() { self.x = 0; }
  fn moveBy(mut self, dx : i32, dy : i32) : void { self.x = dx; }
}
class Socket {
  h : i32,
  constructor(host : string, port : i32) { self.h = port; }
}
fn run() : void {
  let g : Game = new Game();
  g.moveBy(1, 0);
  g.moveBy(2, 0)
  g.moveBy(3, 0);
  new Socket(\"\");
}
";

/// 0-based line of the first occurrence of `needle` in `src`.
fn line_of(src: &str, needle: &str) -> u32 {
    let idx = src.find(needle).expect("needle present");
    src[..idx].matches('\n').count() as u32
}

/// Decode the delta-encoded semantic tokens into absolute (line, char).
fn decode_lines(data: &[tower_lsp::lsp_types::SemanticToken]) -> Vec<u32> {
    let mut line = 0u32;
    let mut out = Vec::new();
    for t in data {
        line += t.delta_line;
        out.push(line);
    }
    out
}

fn label_text(label: &InlayHintLabel) -> String {
    match label {
        InlayHintLabel::String(s) => s.clone(),
        InlayHintLabel::LabelParts(parts) => parts.iter().map(|p| p.value.clone()).collect(),
    }
}

/// `tag` names this test's own scratch tree. Per test, not shared: both tests
/// here write the same fixture and each removes it when it is done, and the
/// harness runs them in parallel — one deleting the tree between the other's
/// `write` and its `discover` is an empty analysis and a failure that does not
/// reproduce on a re-run.
fn analyzed_doc(tag: &str) -> (Document, PathBuf) {
    let src = scratch_src(tag);
    fs::create_dir_all(src.join("world")).unwrap();
    fs::write(src.join("world/util.axle"), "fn noop() : void { }\n").unwrap();
    let main = src.join("main.axle");
    fs::write(&main, MAIN).unwrap();

    let model = discover(&main);
    let report = analyze_project(&model, &main, MAIN);
    assert!(
        report.analysis.is_some(),
        "multi-file recovering analysis must keep an analysis through the missing `;`"
    );
    assert!(
        !report.parse_errors.is_empty(),
        "the missing `;` must still be reported as a parse error"
    );

    let mut doc = Document::new(MAIN, 1);
    doc.path = Some(main.clone());
    doc.report = Some(report);
    (doc, src)
}

#[test]
fn test_multifile_missing_semicolon_colours_lines_after_the_error() {
    let (doc, src) = analyzed_doc("colour");
    let toks = semantic_tokens::tokens(&doc);
    let after = line_of(MAIN, "g.moveBy(3, 0)"); // the call AFTER the missing `;`
    let lines = decode_lines(&toks.data);

    // Monotonic delta encoding — a malformed (decreasing) set makes VS Code
    // drop ALL tokens, which is the "decolor" symptom.
    assert!(
        lines.windows(2).all(|w| w[0] <= w[1]),
        "semantic-token lines must be non-decreasing (well-formed deltas), got {lines:?}"
    );
    assert!(
        lines.iter().any(|&l| l >= after),
        "a missing `;` must not blank colouring after it — expected a token on/after line {after}, \
         token lines: {lines:?}"
    );

    let _ = fs::remove_dir_all(src.parent().unwrap());
}

#[test]
fn test_multifile_missing_semicolon_keeps_parameter_inlay_hints() {
    let (doc, src) = analyzed_doc("hints");
    let range = Range::new(Position::new(0, 0), Position::new(100, 0));
    let hints = inlay_hints::hints_in_range(&doc, range);
    let after = line_of(MAIN, "g.moveBy(3, 0)");

    let has_after = hints.iter().any(|h| {
        h.position.line >= after
            && (label_text(&h.label).contains("dx") || label_text(&h.label).contains("dy"))
    });
    assert!(
        has_after,
        "parameter inlay hints must survive after the missing `;` (line {after}); hints: {:?}",
        hints
            .iter()
            .map(|h| (h.position.line, label_text(&h.label)))
            .collect::<Vec<_>>()
    );

    let _ = fs::remove_dir_all(src.parent().unwrap());
}
