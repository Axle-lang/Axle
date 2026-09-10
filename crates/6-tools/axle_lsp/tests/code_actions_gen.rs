//! Generative code actions: fill function arguments, generate constructor,
//! implement trait methods. Each asserts the action surfaces for the
//! right cursor context and that its edit is well-formed.

use tower_lsp::lsp_types::{
    CodeActionContext, CodeActionOrCommand, CodeActionParams, PartialResultParams, Position, Range,
    TextDocumentIdentifier, Url, WorkDoneProgressParams,
};

use axle_lsp::analysis::analyze_once;
use axle_lsp::code_actions;
use axle_lsp::document::Document;

fn doc_with(source: &str) -> Document {
    let mut d = Document::new(source, 1);
    d.report = Some(analyze_once(source, "/tmp/scratch.axle"));
    d
}

fn uri() -> Url {
    Url::parse("file:///tmp/scratch.axle").unwrap()
}

/// Run the code-action handler with the cursor collapsed at `(line, col)`.
fn actions_at(doc: &Document, line: u32, col: u32) -> Vec<CodeActionOrCommand> {
    let pos = Position::new(line, col);
    let params = CodeActionParams {
        text_document: TextDocumentIdentifier { uri: uri() },
        range: Range::new(pos, pos),
        context: CodeActionContext {
            diagnostics: vec![],
            only: None,
            trigger_kind: None,
        },
        work_done_progress_params: WorkDoneProgressParams::default(),
        partial_result_params: PartialResultParams::default(),
    };
    code_actions::actions(doc, &params)
}

/// The first action whose title contains `needle`, with its single edit's
/// inserted text.
fn find_action<'a>(actions: &'a [CodeActionOrCommand], needle: &str) -> Option<(&'a str, String)> {
    actions.iter().find_map(|a| match a {
        CodeActionOrCommand::CodeAction(ca) if ca.title.contains(needle) => {
            let text = ca
                .edit
                .as_ref()
                .and_then(|e| e.changes.as_ref())
                .and_then(|c| c.values().next())
                .and_then(|edits| edits.first())
                .map(|e| e.new_text.clone())
                .unwrap_or_default();
            Some((ca.title.as_str(), text))
        }
        _ => None,
    })
}

#[test]
fn test_fill_arguments_inserts_missing_placeholders() {
    let src = "fn add(a : i32, b : i32) : i32 { return a + b; }\n\
               fn main() : i32 { return add(); }\n";
    let doc = doc_with(src);
    let col = src.lines().nth(1).unwrap().find("add(").unwrap() as u32 + 1;
    let actions = actions_at(&doc, 1, col);
    let (_, text) =
        find_action(&actions, "Fill function arguments").expect("a fill-arguments action on add()");
    assert_eq!(
        text, "a, b",
        "missing args inserted as placeholders: {text:?}"
    );
}

#[test]
fn test_fill_arguments_absent_when_call_is_complete() {
    let src = "fn one(a : i32) : i32 { return a; }\n\
               fn main() : i32 { return one(1); }\n";
    let doc = doc_with(src);
    let col = src.lines().nth(1).unwrap().find("one(").unwrap() as u32 + 1;
    let actions = actions_at(&doc, 1, col);
    assert!(
        find_action(&actions, "Fill function arguments").is_none(),
        "a fully-applied call offers no fill action"
    );
}

#[test]
fn test_generate_constructor_inserts_field_initialisers() {
    let src = "class Point { x : i32 y : i32 }\nfn main() : i32 { return 0; }\n";
    let doc = doc_with(src);
    // Cursor on the class name in the header.
    let col = src.lines().next().unwrap().find("Point").unwrap() as u32 + 1;
    let actions = actions_at(&doc, 0, col);
    let (_, text) =
        find_action(&actions, "Generate constructor").expect("a generate-constructor action");
    assert!(
        text.contains("constructor(x : i32, y : i32)"),
        "constructor takes every field: {text:?}"
    );
    assert!(
        text.contains("self.x = x;") && text.contains("self.y = y;"),
        "constructor assigns every field: {text:?}"
    );
}

#[test]
fn test_generate_constructor_absent_when_one_exists() {
    let src = "class Point {\n\
               x : i32\n\
               constructor(x : i32) { self.x = x; }\n\
               }\nfn main() : i32 { return 0; }\n";
    let doc = doc_with(src);
    let col = src.lines().next().unwrap().find("Point").unwrap() as u32 + 1;
    let actions = actions_at(&doc, 0, col);
    assert!(
        find_action(&actions, "Generate constructor").is_none(),
        "a class with a constructor offers none"
    );
}

#[test]
fn test_implement_interface_methods_inserts_missing_stub() {
    let src = "trait Greeter { fn greet(self) : i32; }\n\
               class Robot : Greeter { }\n\
               fn main() : i32 { return 0; }\n";
    let doc = doc_with(src);
    // Cursor on the class name `Robot` in its header.
    let col = src.lines().nth(1).unwrap().find("Robot").unwrap() as u32 + 1;
    let actions = actions_at(&doc, 1, col);
    let (_, text) =
        find_action(&actions, "Implement trait methods").expect("an implement-methods action");
    assert!(
        text.contains("fn greet(self)"),
        "stub for the missing trait method (leads with the `self` receiver): {text:?}"
    );
}
