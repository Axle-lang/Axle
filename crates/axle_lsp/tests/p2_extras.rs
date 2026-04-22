//! Remaining P2 handler tests: code actions and workspace symbols.

use axle_lsp::analysis::analyze_once;
use axle_lsp::document::Document;
use axle_lsp::{code_actions, workspace_symbols};
use dashmap::DashMap;
use tower_lsp::lsp_types::{
    CodeActionContext, CodeActionOrCommand, CodeActionParams, Diagnostic, NumberOrString,
    PartialResultParams, Position, Range, TextDocumentIdentifier, Url, WorkDoneProgressParams,
};

fn doc_with(source: &str) -> Document {
    let mut d = Document::new(source, 1);
    d.report = Some(analyze_once(source, "/tmp/scratch.axle"));
    d
}

fn uri(path: &str) -> Url {
    format!("file:///tmp/{}", path).parse().unwrap()
}

// -- Code actions -----------------------------------------------------

#[test]
fn code_action_on_e0002_suggests_closest_match() {
    // Sema bails on files with errors (no partial HIR yet — see
    // .claude/docs/specs/12-TOOLING-LSP.md §2.2). So we drive the
    // handler with a *clean* HIR plus a synthetic E0002 diagnostic
    // from the context. This reflects how real editors send code
    // actions: the client holds onto diagnostics for longer than
    // the server holds onto the failed HIR.
    let src = "fn helper_var() : void { }";
    let doc = doc_with(src);
    let fake_diag = Diagnostic {
        range: Range {
            start: Position::new(0, 0),
            end: Position::new(0, 9),
        },
        severity: None,
        code: Some(NumberOrString::String("E0002".into())),
        code_description: None,
        source: Some("axle".into()),
        message: "Undefined variable: helper_vr".into(),
        related_information: None,
        tags: None,
        data: None,
    };
    let params = CodeActionParams {
        text_document: TextDocumentIdentifier {
            uri: uri("scratch.axle"),
        },
        range: fake_diag.range,
        context: CodeActionContext {
            diagnostics: vec![fake_diag],
            only: None,
            trigger_kind: None,
        },
        work_done_progress_params: WorkDoneProgressParams::default(),
        partial_result_params: PartialResultParams::default(),
    };
    let actions = code_actions::actions(&doc, &params);
    assert!(
        !actions.is_empty(),
        "expected at least one Levenshtein-close replacement"
    );
    let title = match &actions[0] {
        CodeActionOrCommand::CodeAction(a) => a.title.as_str(),
        CodeActionOrCommand::Command(_) => panic!("expected a CodeAction, got a Command"),
    };
    assert!(
        title.contains("helper_var"),
        "expected `helper_var` in suggestion title, got: {}",
        title
    );
}

#[test]
fn code_action_without_matching_diagnostic_returns_empty() {
    let src = "fn main() : void { }";
    let doc = doc_with(src);
    let params = CodeActionParams {
        text_document: TextDocumentIdentifier {
            uri: uri("scratch.axle"),
        },
        range: Range {
            start: Position::new(0, 0),
            end: Position::new(0, 0),
        },
        context: CodeActionContext {
            diagnostics: Vec::new(),
            only: None,
            trigger_kind: None,
        },
        work_done_progress_params: WorkDoneProgressParams::default(),
        partial_result_params: PartialResultParams::default(),
    };
    assert!(code_actions::actions(&doc, &params).is_empty());
}

// -- Workspace symbols ------------------------------------------------

#[test]
fn workspace_symbol_search_finds_function_across_open_docs() {
    let docs = DashMap::new();
    docs.insert(uri("a.axle"), doc_with("fn alpha() : void { }"));
    docs.insert(uri("b.axle"), doc_with("fn beta() : void { }"));
    docs.insert(uri("c.axle"), doc_with("fn gamma() : void { }"));

    let results = workspace_symbols::search(&docs, "a");
    let names: Vec<_> = results.iter().map(|s| s.name.as_str()).collect();
    assert!(names.contains(&"alpha"), "missing alpha in {:?}", names);
    assert!(names.contains(&"beta"), "missing beta in {:?}", names);
    assert!(names.contains(&"gamma"), "missing gamma in {:?}", names);
}

#[test]
fn workspace_symbol_filters_to_query() {
    let docs = DashMap::new();
    docs.insert(uri("a.axle"), doc_with("fn alpha() : void { }"));
    docs.insert(uri("b.axle"), doc_with("fn beta() : void { }"));

    let results = workspace_symbols::search(&docs, "alph");
    let names: Vec<_> = results.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names, vec!["alpha"], "filter should trim to alpha only");
}

#[test]
fn workspace_symbol_empty_query_returns_everything() {
    let docs = DashMap::new();
    docs.insert(uri("a.axle"), doc_with("fn alpha() : void { }"));

    let results = workspace_symbols::search(&docs, "");
    assert!(!results.is_empty());
}
