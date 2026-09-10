//! Workstream-3 IDE features: lambda-parameter type inlay hints and the
//! `_`-prefix / remove quick fixes for the unused-binding lint.

use tower_lsp::lsp_types::{
    CodeActionContext, CodeActionOrCommand, CodeActionParams, Diagnostic, InlayHintKind,
    NumberOrString, PartialResultParams, Position, Range, TextDocumentIdentifier, Url,
    WorkDoneProgressParams,
};

use axle_lsp::analysis::analyze_once;
use axle_lsp::document::Document;
use axle_lsp::{code_actions, inlay_hints, lints};

const PATH: &str = "/tmp/scratch.axle";

fn doc_with(src: &str) -> Document {
    let mut d = Document::new(src, 1);
    d.report = Some(analyze_once(src, PATH));
    d
}

fn uri() -> Url {
    "file:///tmp/scratch.axle".parse().unwrap()
}

fn full_range() -> Range {
    Range::new(Position::new(0, 0), Position::new(100, 0))
}

// -- Lambda parameter type hints -------------------------------------

#[test]
fn test_lambda_inlay_hints_annotate_inferred_param() {
    // `(x) => x + 1` — `x` carries no annotation but its type is pinned by
    // the `let`'s `(i32) => i32` target, so a `: T` type hint sits just past
    // the name (inside the parens, before the `)`). A bare `let f = (x) =>
    // …` is rejected up front (E0730: an un-annotated lambda parameter needs
    // an inferable target), so the hint only ever applies where a target
    // type exists.
    let src = "fn main() : void { let f : (i32) => i32 = (x) => x + 1; }";
    let doc = doc_with(src);
    let hints = inlay_hints::hints_in_range(&doc, full_range());

    let x_idx = src.find("(x)").expect("lambda present") + 1; // the `x`
    let anchor_col = (x_idx + 1) as u32; // just past `x` → the `)`
    let lambda_hint = hints.iter().any(|h| {
        h.kind == Some(InlayHintKind::TYPE)
            && h.position.line == 0
            && h.position.character == anchor_col
    });
    assert!(
        lambda_hint,
        "an inferred lambda param `x` should get a `: T` hint just past it; hints: {hints:?}"
    );
}

#[test]
fn test_lambda_inlay_hints_skip_annotated_param() {
    // `(x : i32) => …` already spells the type — no hint anywhere inside
    // the parameter parens. (The inferred `let f` keeps its own hint
    // before the `=`, which sits outside the parens.)
    let src = "fn main() : void { let f = (x : i32) => x + 1; }";
    let doc = doc_with(src);
    let hints = inlay_hints::hints_in_range(&doc, full_range());

    let open = src.find('(').expect("open paren") as u32;
    let close = src.find(')').expect("close paren") as u32;
    let inside_parens = hints.iter().any(|h| {
        h.kind == Some(InlayHintKind::TYPE)
            && h.position.line == 0
            && h.position.character > open
            && h.position.character <= close
    });
    assert!(
        !inside_parens,
        "an annotated lambda param must not get a type hint; hints: {hints:?}"
    );
}

#[test]
fn test_named_function_value_gets_no_lambda_hint() {
    // `let g : … = inc;` binds a bare named-function value, not a lambda.
    // Its `FnValue` node shares a kind with a hoisted lambda, but its span
    // is the identifier `inc`, not a `(…)` head — so the hoisted-lambda hint
    // path must not fire and scan the `(i32)` of the type annotation.
    let src = "fn inc(a : i32) : i32 { return a + 1; } \
               fn main() : void { let g : (i32) => i32 = inc; }";
    let doc = doc_with(src);
    let hints = inlay_hints::hints_in_range(&doc, full_range());

    let spurious = hints.iter().any(|h| h.kind == Some(InlayHintKind::TYPE));
    assert!(
        !spurious,
        "a named-function value must not receive a lambda type hint; hints: {hints:?}"
    );
}

// -- Unused-binding quick fixes --------------------------------------

/// Drive the code-action handler with a single `axle.unused` diagnostic
/// over `name`'s range in `src`.
fn unused_actions(src: &str, name: &str, message: &str) -> Vec<CodeActionOrCommand> {
    let doc = doc_with(src);
    let idx = src.find(name).expect("binding present");
    let col = idx as u32;
    let diag = Diagnostic {
        range: Range::new(
            Position::new(0, col),
            Position::new(0, col + name.len() as u32),
        ),
        code: Some(NumberOrString::String(lints::UNUSED.to_string())),
        message: message.to_string(),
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
    code_actions::actions(&doc, &params)
}

fn action_titled<'a>(
    actions: &'a [CodeActionOrCommand],
    needle: &str,
) -> Option<&'a tower_lsp::lsp_types::CodeAction> {
    actions.iter().find_map(|a| match a {
        CodeActionOrCommand::CodeAction(ca) if ca.title.contains(needle) => Some(ca),
        _ => None,
    })
}

fn first_edit(ca: &tower_lsp::lsp_types::CodeAction) -> &tower_lsp::lsp_types::TextEdit {
    ca.edit
        .as_ref()
        .and_then(|e| e.changes.as_ref())
        .and_then(|c| c.values().next())
        .and_then(|edits| edits.first())
        .expect("the action carries a single-file edit")
}

#[test]
fn test_unused_local_offers_prefix_and_remove() {
    let src = "fn main() : i32 { let y = 1; return 0; }";
    let msg = "unused variable `y` (prefix with `_` to silence)";
    let actions = unused_actions(src, "y", msg);

    // "Prefix with `_`" inserts a zero-width `_` at the name token.
    let prefix = action_titled(&actions, "Prefix with `_`").expect("a `_`-prefix action");
    let edit = first_edit(prefix);
    assert_eq!(edit.new_text, "_", "the prefix edit must insert just `_`");
    assert_eq!(
        edit.range.start, edit.range.end,
        "the prefix edit must be a zero-width insert at the name"
    );

    // "Remove unused `y`" deletes the whole `let y = 1;` statement.
    let remove = action_titled(&actions, "Remove unused `y`").expect("a remove action");
    let edit = first_edit(remove);
    assert!(
        edit.new_text.is_empty(),
        "the remove edit must be a pure deletion"
    );
    assert!(
        edit.range.end.character > edit.range.start.character,
        "the remove edit must span the declaration, got {:?}",
        edit.range
    );
    // The span should start at the `let` keyword, not the name.
    let let_col = src.find("let y").expect("let present") as u32;
    assert_eq!(
        edit.range.start.character, let_col,
        "removal should delete from the `let` keyword"
    );
}

#[test]
fn test_unused_param_offers_prefix_only() {
    // Removing a parameter would change the signature — only the
    // `_`-prefix is offered for an unused parameter.
    let src = "fn f(a : i32, b : i32) : i32 { return a; }\nfn main() : i32 { return f(1, 2); }";
    let msg = "unused parameter `b` (prefix with `_` to silence)";
    let doc = doc_with(src);
    // `b` of the declaration is on line 0; locate it precisely.
    let b_idx = src.find("b : i32").expect("param present");
    let col = b_idx as u32;
    let diag = Diagnostic {
        range: Range::new(Position::new(0, col), Position::new(0, col + 1)),
        code: Some(NumberOrString::String(lints::UNUSED.to_string())),
        message: msg.to_string(),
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

    assert!(
        action_titled(&actions, "Prefix with `_`").is_some(),
        "an unused parameter should offer the `_`-prefix fix"
    );
    assert!(
        action_titled(&actions, "Remove unused").is_none(),
        "an unused parameter must NOT offer a removal (it changes the signature)"
    );
}
