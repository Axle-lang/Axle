//! A parse error in one file of a MULTI-FILE project must not blank the
//! symbols defined in the *other* files. Reproduces the real editor report:
//! a missing `;` (or a stray character) in `main.axle`'s body used to make
//! the dependency-graph builder fail to read `main`'s `use` edges, so every
//! sibling module dropped out of the compilation unit and the analysis fell
//! back to single-file — leaving every cross-file reference undefined and the
//! whole file red.
//!
//! The fix keeps the `use` extraction resilient, so the sibling `Widget`
//! still resolves while `main` carries its local parse error.

use std::fs;
use std::path::PathBuf;
use std::process;

use axle_lsp::analysis::analyze_project;
use axle_project::discover;

/// `lib.axle` defines the cross-file symbol; `main.axle` imports and uses it
/// with a typo (`needle`) injected into the body.
fn project_with_main(tag: &str, main_src: &str) -> (PathBuf, axle_lsp::analysis::AnalysisReport) {
    let dir = std::env::temp_dir()
        .join(format!("axle_lsp_xfile_{}_{}", process::id(), tag))
        .join("src");
    fs::create_dir_all(&dir).expect("create scratch src");
    fs::write(
        dir.join("lib.axle"),
        "class Widget {\n  v : i32,\n  constructor() { self.v = 0; }\n  pub fn ping(self) : i32 { return self.v; }\n}\n",
    )
    .expect("write lib.axle");
    let main = dir.join("main.axle");
    fs::write(&main, main_src).expect("write main.axle");

    let model = discover(&main);
    let report = analyze_project(&model, &main, main_src);
    (dir, report)
}

const MAIN_CLEAN: &str = "\
use crate::lib::Widget;
fn run() : void {
  let w : Widget = new Widget();
  let a : i32 = w.ping();
  let b : i32 = w.ping();
}
";

/// Missing `;` after the first `w.ping()` call.
const MAIN_MISSING_SEMI: &str = "\
use crate::lib::Widget;
fn run() : void {
  let w : Widget = new Widget();
  let a : i32 = w.ping()
  let b : i32 = w.ping();
}
";

/// A stray `%` on its own line in the body.
const MAIN_STRAY_CHAR: &str = "\
use crate::lib::Widget;
fn run() : void {
  let w : Widget = new Widget();
  %
  let b : i32 = w.ping();
}
";

fn assert_cross_file_resolves(tag: &str, src: &str, expect_parse_error: bool) {
    let (dir, report) = project_with_main(tag, src);

    assert!(
        report.analysis.is_some(),
        "[{tag}] recovering analysis must keep an analysis"
    );
    if expect_parse_error {
        assert!(
            !report.parse_errors.is_empty(),
            "[{tag}] the injected typo must be reported as a parse error"
        );
    }

    // The regression signature: a body typo in `main.axle` dropping the
    // sibling `lib.axle` would surface as `Undefined type: Widget` (and kin).
    // None must mention `Widget` — the cross-file symbol still resolves.
    let widget_errors: Vec<&str> = report
        .semantic_errors
        .iter()
        .filter(|e| e.message.contains("Widget"))
        .map(|e| e.message.as_str())
        .collect();
    assert!(
        widget_errors.is_empty(),
        "[{tag}] a parse error in main.axle must not cascade into undefined cross-file \
         `Widget` errors; got: {widget_errors:?}"
    );

    let _ = fs::remove_dir_all(dir.parent().unwrap());
}

#[test]
fn test_clean_project_resolves_cross_file_symbol() {
    // Baseline: with no typo, `Widget` resolves and there is no parse error.
    assert_cross_file_resolves("clean", MAIN_CLEAN, false);
}

#[test]
fn test_missing_semicolon_keeps_cross_file_symbol() {
    assert_cross_file_resolves("missing_semi", MAIN_MISSING_SEMI, true);
}

#[test]
fn test_stray_char_keeps_cross_file_symbol() {
    assert_cross_file_resolves("stray_char", MAIN_STRAY_CHAR, true);
}
