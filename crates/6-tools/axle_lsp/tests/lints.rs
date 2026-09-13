//! Unused / prefer-const lints + the `let`→`const` quick fix.

use tower_lsp::lsp_types::{
    CodeActionContext, CodeActionOrCommand, CodeActionParams, Diagnostic, NumberOrString,
    PartialResultParams, Position, Range, TextDocumentIdentifier, Url, WorkDoneProgressParams,
};

use axle_lsp::analysis::analyze_once;
use axle_lsp::document::Document;
use axle_lsp::{code_actions, lints};

const PATH: &str = "/tmp/scratch.axle";

fn lints_of(src: &str) -> Vec<lints::Lint> {
    let report = analyze_once(src, PATH);
    let hir = &report.analysis.as_ref().expect("program compiles").hir;
    lints::collect(hir, report.source_id)
}

fn has(ls: &[lints::Lint], code: &str, needle: &str) -> bool {
    ls.iter()
        .any(|l| l.code == code && l.message.contains(needle))
}

#[test]
fn flags_unused_local() {
    let ls = lints_of("fn main() : i32 { let x = 1; return 0; }");
    assert!(has(&ls, lints::UNUSED, "`x`"), "x should be unused");
}

#[test]
fn flags_unused_param() {
    let ls =
        lints_of("fn f(a : i32, b : i32) : i32 { return a; }\nfn main() : i32 { return f(1, 2); }");
    assert!(has(&ls, lints::UNUSED, "`b`"), "b should be unused");
    assert!(!has(&ls, lints::UNUSED, "`a`"), "a is used");
}

#[test]
fn prefers_const_for_unmutated_let() {
    let ls = lints_of("fn main() : i32 { let x = 1; return x; }");
    assert!(
        has(&ls, lints::PREFER_CONST, "`x`"),
        "an unmutated let should suggest const"
    );
}

#[test]
fn reassigned_let_is_neither_unused_nor_const() {
    let ls = lints_of("fn main() : i32 { let x = 1; x = 2; return x; }");
    assert!(
        !ls.iter().any(|l| l.message.contains("`x`")),
        "a used, reassigned let must not be flagged: {:?}",
        ls.iter().map(|l| &l.message).collect::<Vec<_>>()
    );
}

#[test]
fn underscore_prefix_silences_unused() {
    let ls = lints_of("fn main() : i32 { let _scratch = 1; return 0; }");
    assert!(
        !has(&ls, lints::UNUSED, "_scratch"),
        "`_`-prefixed is allowed unused"
    );
}

#[test]
fn prefer_const_action_rewrites_let_to_const() {
    let src = "fn main() : i32 { let x = 1; return x; }";
    let mut doc = Document::new(src, 1);
    doc.report = Some(analyze_once(src, PATH));
    let uri: Url = "file:///tmp/scratch.axle".parse().unwrap();
    let xcol = (src.find("let x").unwrap() + 4) as u32;
    let diag = Diagnostic {
        range: Range::new(Position::new(0, xcol), Position::new(0, xcol + 1)),
        code: Some(NumberOrString::String(lints::PREFER_CONST.to_string())),
        ..Default::default()
    };
    let params = CodeActionParams {
        text_document: TextDocumentIdentifier { uri },
        range: diag.range,
        context: CodeActionContext {
            diagnostics: vec![diag],
            only: None,
            trigger_kind: None,
        },
        work_done_progress_params: WorkDoneProgressParams::default(),
        partial_result_params: PartialResultParams::default(),
    };
    let actions = code_actions::actions(&doc, &params);
    let edit_new_text = actions.iter().find_map(|a| match a {
        CodeActionOrCommand::CodeAction(ca) if ca.title.contains("const") => ca
            .edit
            .as_ref()
            .and_then(|e| e.changes.as_ref())
            .and_then(|c| c.values().next())
            .and_then(|edits| edits.first())
            .map(|te| te.new_text.clone()),
        _ => None,
    });
    assert_eq!(
        edit_new_text.as_deref(),
        Some("const"),
        "expected a let→const quick fix"
    );
}
