//! The typo fix of an undefined name offers only locals still in scope where
//! the name was written, never one declared in a block that already closed.

use tower_lsp::lsp_types::{
    CodeActionContext, CodeActionOrCommand, CodeActionParams, Diagnostic, NumberOrString,
    PartialResultParams, Position, Range, TextDocumentIdentifier, Url, WorkDoneProgressParams,
};

use axle_lsp::analysis::analyze_once;
use axle_lsp::code_actions;
use axle_lsp::document::Document;
use axle_sema::ErrorCode;

const PATH: &str = "/tmp/scratch.axle";
const TYPO: &str = "totl";

/// Titles of the quick fixes offered for the first `TYPO` in a one-line `src`.
fn titles_for_typo(src: &str) -> Vec<String> {
    let start = u32::try_from(src.find(TYPO).expect("the typo is present")).unwrap();
    let end = start + u32::try_from(TYPO.len()).unwrap();
    let mut doc = Document::new(src, 1);
    doc.report = Some(analyze_once(src, PATH));
    let diag = Diagnostic {
        range: Range::new(Position::new(0, start), Position::new(0, end)),
        code: Some(NumberOrString::String(
            ErrorCode::E0002.stable_id().to_string(),
        )),
        message: format!("Undefined variable: {TYPO}"),
        ..Default::default()
    };
    let params = CodeActionParams {
        text_document: TextDocumentIdentifier {
            uri: "file:///tmp/scratch.axle".parse::<Url>().unwrap(),
        },
        range: diag.range,
        context: CodeActionContext {
            diagnostics: vec![diag],
            only: None,
            trigger_kind: None,
        },
        work_done_progress_params: WorkDoneProgressParams::default(),
        partial_result_params: PartialResultParams::default(),
    };
    code_actions::actions(&doc, &params)
        .into_iter()
        .filter_map(|a| match a {
            CodeActionOrCommand::CodeAction(ca) => Some(ca.title),
            CodeActionOrCommand::Command(_) => None,
        })
        .collect()
}

#[test]
fn test_undefined_name_fix_local_of_closed_block_not_offered() {
    let src = "fn f(c : bool) : i32 { if c { let total : i32 = 1; } return totl; }";
    let titles = titles_for_typo(src);
    assert!(
        !titles.iter().any(|t| t.contains("`total`")),
        "a local of a closed block was offered: {titles:?}"
    );
}

#[test]
fn test_undefined_name_fix_local_of_open_block_offered() {
    let src = "fn f(c : bool) : i32 { let total : i32 = 1; return totl; }";
    let titles = titles_for_typo(src);
    assert!(
        titles.iter().any(|t| t == "Replace `totl` with `total`"),
        "{titles:?}"
    );
}
