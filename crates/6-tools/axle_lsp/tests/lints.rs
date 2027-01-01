//! Unused / unused-`mut` lints + the drop-the-`mut` quick fix.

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
    lints::collect(hir, report.source_id, &report.semantic_errors)
}

fn has(ls: &[lints::Lint], code: &str, needle: &str) -> bool {
    ls.iter()
        .any(|l| l.finding.code() == code && l.message.contains(needle))
}

#[test]
fn flags_unused_local() {
    let ls = lints_of("fn main() : i32 { let x = 1; return 0; }");
    assert!(has(&ls, lints::UNUSED, "`x`"), "x should be unused");
}

/// What the compiler refused is not in the program, and may be where the binding is
/// used: greying it out would send the author to the wrong line.
#[test]
fn test_lints_a_body_with_an_error_says_nothing_of_its_bindings() {
    let refused = "fn f() : i32 { let x = 1; absent(x).go(); return 0; }";
    let ls = lints_of(&format!(
        "{refused}\nfn main() : i32 {{ let y = 1; return f(); }}"
    ));
    assert!(!has(&ls, lints::UNUSED, "`x`"), "its body is refused");
    assert!(has(&ls, lints::UNUSED, "`y`"), "the next body is whole");
}

#[test]
fn flags_unused_param() {
    let ls =
        lints_of("fn f(a : i32, b : i32) : i32 { return a; }\nfn main() : i32 { return f(1, 2); }");
    assert!(has(&ls, lints::UNUSED, "`b`"), "b should be unused");
    assert!(!has(&ls, lints::UNUSED, "`a`"), "a is used");
}

#[test]
fn flags_var_that_is_never_reassigned() {
    let ls = lints_of("fn main() : i32 { var x = 1; return x; }");
    assert!(
        has(&ls, lints::UNUSED_VAR, "`x`"),
        "a `var` nothing reassigns should be reported"
    );
}

#[test]
fn a_plain_let_is_never_flagged_as_unused_var() {
    // `let x` is already the stronger promise: reporting it would offer a fix
    // that rewrites the source to itself.
    let ls = lints_of("fn main() : i32 { let x = 1; return x; }");
    assert!(
        !has(&ls, lints::UNUSED_VAR, "`x`"),
        "a `let` has no `var` to turn into one"
    );
}

#[test]
fn reassigned_var_is_not_flagged() {
    let ls = lints_of("fn main() : i32 { var x = 1; x = 2; return x; }");
    assert!(
        !ls.iter().any(|l| l.message.contains("`x`")),
        "a reassigned `var` must not be flagged: {:?}",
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
fn var_to_let_action_rewrites_var_to_let() {
    let src = "fn main() : i32 { var x = 1; return x; }";
    let mut doc = Document::new(src, 1);
    doc.report = Some(analyze_once(src, PATH));
    let uri: Url = "file:///tmp/scratch.axle".parse().unwrap();
    let xcol = (src.find("var x").unwrap() + 4) as u32;
    let diag = Diagnostic {
        range: Range::new(Position::new(0, xcol), Position::new(0, xcol + 1)),
        code: Some(NumberOrString::String(lints::UNUSED_VAR.to_string())),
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
    let edit = actions.iter().find_map(|a| match a {
        CodeActionOrCommand::CodeAction(ca) if ca.title.contains("Make it a `let`") => ca
            .edit
            .as_ref()
            .and_then(|e| e.changes.as_ref())
            .and_then(|c| c.values().next())
            .and_then(|edits| edits.first())
            .cloned(),
        _ => None,
    });
    let edit = edit.expect("expected a `var` -> `let` quick fix");
    assert_eq!(edit.new_text, "let ");
    // Applied to the line, the edit leaves one space between `let` and the name.
    let start = edit.range.start.character as usize;
    let end = edit.range.end.character as usize;
    let applied = format!("{}{}{}", &src[..start], edit.new_text, &src[end..]);
    assert_eq!(applied, "fn main() : i32 { let x = 1; return x; }");
}
