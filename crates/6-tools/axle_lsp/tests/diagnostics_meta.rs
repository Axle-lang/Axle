//! A diagnostic carries a docs link (`code_description`) and surfaces a
//! sema error's secondary labels as navigable `relatedInformation`.

use std::env;

use tower_lsp::lsp_types::NumberOrString;

use axle_lsp::analysis::analyze_once;
use axle_lsp::diagnostics;

/// An absolute scratch path valid on the host OS. A label's source only
/// becomes navigable `relatedInformation` when its path maps to a
/// `file://` URI, and `Url::from_file_path` rejects a non-absolute path —
/// a Unix `/tmp/...` literal is not absolute on Windows, so the path must
/// come from the platform's own temp dir.
fn scratch_path() -> String {
    env::temp_dir()
        .join("scratch.axle")
        .to_string_lossy()
        .into_owned()
}

#[test]
fn type_mismatch_has_code_link_and_related_label() {
    let src = "fn main() : i32 { let x : i32 = \"hi\"; return x; }";
    let report = analyze_once(src, &scratch_path());
    let diags = diagnostics::collect_for_source(&report, report.source_id);

    let mismatch = diags
        .iter()
        .find(|d| matches!(&d.code, Some(NumberOrString::String(c)) if c == "E0001"))
        .expect("the type mismatch E0001");

    assert!(
        mismatch.code_description.is_some(),
        "a coded diagnostic must link to the error catalogue"
    );
    let related = mismatch
        .related_information
        .as_ref()
        .expect("E0001 attaches a 'declared here' label");
    assert!(
        !related.is_empty() && !related[0].message.is_empty(),
        "related information must carry a non-empty labelled location"
    );
}

#[test]
fn every_diagnostic_is_sourced_and_coded() {
    // A lexer / parser / sema error path each gets a `source` + a `code`
    // (lexer / parser errors carry the stable `lex` / `parse` ids) so the
    // editor can filter and link them.
    let src = "fn main() : i32 { let x : i32 = \"hi\"; return x; }";
    let report = analyze_once(src, &scratch_path());
    for d in diagnostics::collect_for_source(&report, report.source_id) {
        assert_eq!(d.source.as_deref(), Some("axle"), "missing source on {d:?}");
        assert!(d.code.is_some(), "missing code on {d:?}");
        assert!(d.code_description.is_some(), "missing docs link on {d:?}");
    }
}
