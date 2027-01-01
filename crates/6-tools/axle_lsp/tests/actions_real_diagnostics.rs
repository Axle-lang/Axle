//! Quick fixes driven by diagnostics built from the real lint pass, so the
//! range is the one the editor receives (the whole declaration), not a
//! hand-picked identifier range.

use tower_lsp::lsp_types::{
    CodeAction, CodeActionContext, CodeActionOrCommand, CodeActionParams, Diagnostic,
    NumberOrString, PartialResultParams, Position, Range, TextDocumentIdentifier, TextEdit, Url,
    WorkDoneProgressParams,
};

use axle_lsp::analysis::analyze_once;
use axle_lsp::document::Document;
use axle_lsp::{code_actions, lints};

const PATH: &str = "/tmp/scratch.axle";

/// Actions for the first lint whose code is `code`, over a single-line `src`.
fn actions_for_lint(src: &str, code: &str) -> Vec<CodeAction> {
    let report = analyze_once(src, PATH);
    let hir = &report.analysis.as_ref().expect("program compiles").hir;
    let lint = lints::collect(hir, report.source_id, &report.semantic_errors)
        .into_iter()
        .find(|l| l.finding.code() == code)
        .expect("the lint fires");
    let mut doc = Document::new(src, 1);
    doc.report = Some(report);
    let diag = Diagnostic {
        range: Range::new(
            Position::new(0, lint.span.start()),
            Position::new(0, lint.span.end()),
        ),
        code: Some(NumberOrString::String(code.to_string())),
        message: lint.message,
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
            CodeActionOrCommand::CodeAction(ca) => Some(ca),
            CodeActionOrCommand::Command(_) => None,
        })
        .collect()
}

fn edit_of(action: &CodeAction) -> &TextEdit {
    action
        .edit
        .as_ref()
        .and_then(|e| e.changes.as_ref())
        .and_then(|c| c.values().next())
        .and_then(|edits| edits.first())
        .expect("a single-file edit")
}

/// Apply a one-line edit to a one-line source.
fn apply(src: &str, edit: &TextEdit) -> String {
    let (s, e) = (
        edit.range.start.character as usize,
        edit.range.end.character as usize,
    );
    format!("{}{}{}", &src[..s], edit.new_text, &src[e..])
}

#[test]
fn test_prefix_action_real_range_inserts_before_name_not_before_let() {
    let src = "fn main() : i32 { let y = 1; return 0; }";
    let actions = actions_for_lint(src, lints::UNUSED);
    let prefix = actions
        .iter()
        .find(|a| a.title.contains("Prefix with `_`"))
        .expect("prefix action");
    assert_eq!(
        apply(src, edit_of(prefix)),
        "fn main() : i32 { let _y = 1; return 0; }"
    );
}

#[test]
fn test_remove_action_keeps_impure_initialiser() {
    let src = "fn g() : i32 { return 1; } fn main() : i32 { let y = g(); return 0; }";
    let actions = actions_for_lint(src, lints::UNUSED);
    let remove = actions
        .iter()
        .find(|a| a.title.contains("Remove unused `y`"))
        .expect("remove action");
    assert!(
        remove.title.contains("keep its initialiser"),
        "title: {}",
        remove.title
    );
    assert_eq!(
        apply(src, edit_of(remove)),
        "fn g() : i32 { return 1; } fn main() : i32 { g(); return 0; }"
    );
}

#[test]
fn test_remove_action_drops_pure_initialiser() {
    let src = "fn main() : i32 { let y = 1; return 0; }";
    let actions = actions_for_lint(src, lints::UNUSED);
    let remove = actions
        .iter()
        .find(|a| a.title.contains("Remove unused `y`"))
        .expect("remove action");
    let applied = apply(src, edit_of(remove));
    assert!(
        !applied.contains("let") && applied.contains("return 0;"),
        "declaration removed, rest kept: {applied}"
    );
}

#[test]
fn test_var_to_let_real_range_rewrites_keyword() {
    let src = "fn main() : i32 { var x = 1; return x; }";
    let actions = actions_for_lint(src, lints::UNUSED_VAR);
    let fix = actions
        .iter()
        .find(|a| a.title.contains("Make it a `let`"))
        .expect("var -> let action");
    assert_eq!(
        apply(src, edit_of(fix)),
        "fn main() : i32 { let x = 1; return x; }"
    );
}
