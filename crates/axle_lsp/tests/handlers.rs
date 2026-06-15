//! Handler-level integration tests.
//!
//! Instead of spinning a full tower-lsp server with a mock stdio
//! pipe (which demands a whole JSON-RPC harness), these tests poke
//! the pure handler functions with a manually-constructed
//! [`Document`] and assert on the resulting LSP values. All the
//! hard work lives below the `async fn` boundary anyway — the
//! outer dispatcher is only a 10-line router per method.

use axle_lsp::analysis::analyze_once;
use axle_lsp::document::Document;
use axle_lsp::{code_actions, completion, document_symbols, goto, hover};
use tower_lsp::lsp_types::{Position, Url};

const URI: &str = "file:///tmp/scratch.axle";

fn doc_with(source: &str) -> Document {
    let mut d = Document::new(source, 1);
    d.report = Some(analyze_once(source, "/tmp/scratch.axle"));
    d
}

fn uri() -> Url {
    URI.parse().unwrap()
}

#[test]
fn hover_on_int_literal_shows_i32() {
    let doc = doc_with("fn main() : void { let x = 42; }");
    // "42" starts at byte 27 → the `4`. Cursor on the `2`.
    let pos = Position::new(0, 28);
    let h = hover::hover_at(&doc, pos).expect("hover on int literal must return a payload");
    let text = match h.contents {
        tower_lsp::lsp_types::HoverContents::Markup(m) => m.value,
        other => panic!("expected Markup contents, got {:?}", other),
    };
    assert!(
        text.contains("i32"),
        "hover should mention i32, got:\n{}",
        text
    );
    assert!(text.contains("integer literal"));
}

/// Line/column of `needle` (plus `within` bytes into it) in `src`.
fn pos_of(src: &str, needle: &str, within: usize) -> Position {
    let idx = src.find(needle).expect("needle present") + within;
    let prefix = &src[..idx];
    let line = prefix.matches('\n').count() as u32;
    let col = (idx - prefix.rfind('\n').map(|n| n + 1).unwrap_or(0)) as u32;
    Position::new(line, col)
}

#[test]
fn hover_on_documented_call_shows_description_and_tags() {
    let src = "/** Adds two ints.\n * @param a the left addend\n * @return the sum */\n\
               fn add(a : i32, b : i32) : i32 { return a + b; }\n\
               fn main() : void { let r = add(1, 2); }";
    let doc = doc_with(src);
    // Cursor on the `add` of the call site in `main`.
    let h = hover::hover_at(&doc, pos_of(src, "add(1", 1)).expect("hover on call");
    let text = match h.contents {
        tower_lsp::lsp_types::HoverContents::Markup(m) => m.value,
        other => panic!("expected Markup, got {:?}", other),
    };
    assert!(
        text.contains("Adds two ints."),
        "missing description:\n{text}"
    );
    assert!(text.contains("**Parameters**"), "missing params:\n{text}");
    assert!(
        text.contains("the left addend"),
        "missing @param body:\n{text}"
    );
    assert!(text.contains("**Returns**"), "missing returns:\n{text}");
    assert!(text.contains("the sum"), "missing @return body:\n{text}");
}

#[test]
fn hover_on_stdlib_call_shows_metadata_doc() {
    // `now()` is a documented prelude free function — hovering its
    // call must surface the doc carried in the embedded metadata.
    let src = "fn main() : void { let t = now(); }";
    let doc = doc_with(src);
    let h = hover::hover_at(&doc, pos_of(src, "now(", 1)).expect("hover on stdlib call");
    let text = match h.contents {
        tower_lsp::lsp_types::HoverContents::Markup(m) => m.value,
        other => panic!("expected Markup, got {:?}", other),
    };
    assert!(
        text.contains("milliseconds since the Unix epoch"),
        "stdlib doc missing from hover:\n{text}"
    );
}

#[test]
fn code_action_offers_stdlib_auto_import() {
    use tower_lsp::lsp_types::{
        CodeActionContext, CodeActionOrCommand, CodeActionParams, Diagnostic, NumberOrString,
        PartialResultParams, Range, TextDocumentIdentifier, WorkDoneProgressParams,
    };
    let src = "fn main() : void { let m = new HashMap<i32, i32>(); }";
    let doc = doc_with(src);
    let diag = Diagnostic {
        range: Range::new(Position::new(0, 31), Position::new(0, 38)),
        code: Some(NumberOrString::String("E0002".into())),
        message: "`HashMap` is not in scope".into(),
        ..Default::default()
    };
    let params = CodeActionParams {
        text_document: TextDocumentIdentifier { uri: uri() },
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
    let import = actions.iter().find_map(|a| match a {
        CodeActionOrCommand::CodeAction(ca) if ca.title.contains("Import `HashMap`") => Some(ca),
        _ => None,
    });
    let import = import.expect("an auto-import action for HashMap");
    assert!(
        import.title.contains("std::collections"),
        "import path in title: {}",
        import.title
    );
    // The edit inserts a `use …::HashMap;` line.
    let edit = import
        .edit
        .as_ref()
        .and_then(|e| e.changes.as_ref())
        .unwrap();
    let text = &edit.values().next().unwrap()[0].new_text;
    assert!(
        text.starts_with("use std::collections") && text.contains("HashMap;"),
        "edit text: {text:?}"
    );
}

#[test]
fn stdlib_metadata_carries_recovered_docs() {
    // Guards the whole Phase-3 pipeline: build-time `/** */` scan →
    // metadata fields → embedded blob → decode. If the build scan
    // breaks, stdlib hover/completion silently lose all prose.
    let meta = axle_lsp::stdlib::stdlib();
    let fn_docs = meta
        .modules
        .iter()
        .flat_map(|m| &m.hir.functions)
        .filter(|f| f.doc.is_some())
        .count();
    let class_docs = meta
        .modules
        .iter()
        .flat_map(|m| &m.hir.classes)
        .filter(|c| c.doc.is_some())
        .count();
    assert!(fn_docs > 0, "no stdlib function carries a recovered doc");
    assert!(class_docs > 0, "no stdlib class carries a recovered doc");
}

#[test]
fn hover_returns_none_outside_any_node() {
    let doc = doc_with("fn main() : void { }");
    // Position well past end of file.
    let pos = Position::new(100, 0);
    assert!(hover::hover_at(&doc, pos).is_none());
}

#[test]
fn goto_definition_on_local_resolves_to_declaration() {
    // The second `x` (reference in `x + 1`) should navigate to the
    // first `x` (declaration).
    let src = "fn main() : i32 { let x = 1; return x + 0; }";
    let doc = doc_with(src);
    // "return x + 0" — the `x` sits at byte 36.
    let loc = goto::definition_at(&doc, &uri(), Position::new(0, 36));
    assert!(loc.is_some(), "expected a location for the local reference");
    let loc = loc.unwrap();
    // The declaration `let x = 1` has `x` starting at byte 22; line 0.
    assert_eq!(loc.range.start.line, 0);
}

#[test]
fn document_symbols_lists_top_level_function() {
    let doc = doc_with("fn helper() : void { } fn main() : void { helper(); }");
    let syms = document_symbols::symbols(&doc);
    let names: Vec<_> = syms.iter().map(|s| s.name.as_str()).collect();
    assert!(names.contains(&"main"), "missing main in {:?}", names);
    assert!(names.contains(&"helper"), "missing helper in {:?}", names);
}

#[test]
fn document_symbols_detail_shows_error_set() {
    // `IOException` is auto-imported from `std/lang`; the error set is
    // part of the function's surface and must reach the outline detail.
    let doc = doc_with("fn lookup(k : string) : i32 ! IOException { throw IOException(k); }");
    let syms = document_symbols::symbols(&doc);
    let lookup = syms
        .iter()
        .find(|s| s.name == "lookup")
        .expect("lookup symbol present");
    let detail = lookup.detail.clone().unwrap_or_default();
    assert!(
        detail.contains("! IOException"),
        "outline detail should carry the `!` error set, got: {detail:?}"
    );
}

#[test]
fn completion_includes_keywords_and_stdlib_and_user_symbols() {
    use tower_lsp::lsp_types::Position;
    let doc = doc_with("fn my_helper() : void { }");
    // Bare-identifier context: cursor on line 0 col 0 → empty
    // prefix, no `.`/`::`, so the handler returns keywords +
    // snippets + user fns + stdlib free fns / types / classes.
    let items = completion::items(&doc, Position::new(0, 0));
    let labels: Vec<_> = items.iter().map(|i| i.label.as_str()).collect();
    assert!(labels.contains(&"fn"), "missing keyword `fn`");
    assert!(labels.contains(&"let"), "missing keyword `let`");
    assert!(labels.contains(&"my_helper"), "missing user symbol");
    // Stdlib classes are surfaced as their bare names — `ArrayList`,
    // `Console`, etc. The mangled `ArrayList.new` form is now reached
    // only through member completion on a receiver of that type.
    assert!(
        labels.iter().any(|l| *l == "Console" || *l == "ArrayList"),
        "expected a stdlib class label in {:?}",
        labels
    );
}

#[test]
fn document_with_sema_error_still_publishes_the_report() {
    // `undefined_var` is unbound → E0002.
    let src = "fn main() : void { let x = undefined_var; }";
    let doc = doc_with(src);
    let report = doc.report.as_ref().unwrap();
    assert!(!report.is_clean());
    assert!(
        !report.semantic_errors.is_empty(),
        "expected semantic errors"
    );
}

#[test]
fn diagnostics_carry_a_source_range() {
    let src = "fn main() : void { let x = undefined_var; }";
    let doc = doc_with(src);
    let diags = axle_lsp::diagnostics::collect(doc.report.as_ref().unwrap());
    assert!(!diags.is_empty());
    // Range must lie inside line 0 (the single-line source).
    assert_eq!(diags[0].range.start.line, 0);
    assert!(diags[0].range.end.character > diags[0].range.start.character);
}
