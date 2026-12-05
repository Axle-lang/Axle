//! Regression tests for the LSP consolidation pass: UTF-16 semantic
//! token columns, semantic-tokens range, documentHighlight Read/Write,
//! call hierarchy, structured code-action data, and `///` line-doc hover.

use tower_lsp::lsp_types::{DocumentHighlightKind, HoverContents, Position, Range, SemanticTokens};

use axle_lsp::analysis::analyze_once;
use axle_lsp::document::Document;
use axle_lsp::{call_hierarchy, code_actions, highlight, hover, inlay_hints, semantic_tokens};

fn doc_with(source: &str) -> Document {
    let mut d = Document::new(source, 1);
    d.report = Some(analyze_once(source, "/tmp/scratch.axle"));
    d
}

fn uri() -> tower_lsp::lsp_types::Url {
    tower_lsp::lsp_types::Url::parse("file:///tmp/scratch.axle").unwrap()
}

fn pos_of(src: &str, needle: &str, within: usize) -> Position {
    let idx = src.find(needle).expect("needle present") + within;
    let prefix = &src[..idx];
    let line = prefix.matches('\n').count() as u32;
    let col = (idx - prefix.rfind('\n').map(|n| n + 1).unwrap_or(0)) as u32;
    Position::new(line, col)
}

/// Decode the delta-encoded vector into absolute tuples.
fn decode(toks: &SemanticTokens) -> Vec<(u32, u32, u32, u32)> {
    let mut out = Vec::new();
    let (mut line, mut character) = (0u32, 0u32);
    for t in &toks.data {
        if t.delta_line == 0 {
            character += t.delta_start;
        } else {
            line += t.delta_line;
            character = t.delta_start;
        }
        out.push((line, character, t.length, t.token_type));
    }
    out
}

#[test]
fn test_semantic_tokens_columns_are_utf16_not_bytes() {
    // The multi-byte `é` (2 UTF-8 bytes, 1 UTF-16 unit) sits before the
    // `s` read on the same line. A byte-based column would shift the
    // token one unit right; the UTF-16 conversion keeps it on `s`.
    let src = "fn main() : void { var s = \"café\"; let y = s; }";
    let doc = doc_with(src);
    let decoded = decode(&semantic_tokens::tokens(&doc));

    let read_byte = src.find("= s;").expect("read site") + 2;
    let expected_col: u32 = src[..read_byte].chars().map(|c| c.len_utf16() as u32).sum();
    assert!(
        decoded
            .iter()
            .any(|(line, ch, len, ty)| *line == 0 && *ch == expected_col && *len == 1 && *ty == 0),
        "expected a VARIABLE token at UTF-16 column {expected_col}, got {decoded:?}"
    );
}

#[test]
fn test_semantic_tokens_range_keeps_only_window_lines() {
    let src = "fn main() : void {\n  var a = 1;\n  var b = 2;\n  var c = 3;\n}\n";
    let doc = doc_with(src);
    let range = Range::new(Position::new(2, 0), Position::new(2, 100));
    let decoded = decode(&semantic_tokens::tokens_in_range(&doc, range));
    assert!(
        !decoded.is_empty(),
        "range should still surface line-2 tokens"
    );
    assert!(
        decoded.iter().all(|(line, ..)| *line == 2),
        "range request leaked tokens outside line 2: {decoded:?}"
    );
}

#[test]
fn test_document_highlight_marks_local_binding_as_write() {
    let src = "fn main() : i32 { let x = 1; return x + 0; }";
    let doc = doc_with(src);
    let highlights = highlight::highlights_at(&doc, pos_of(src, "return x", 7))
        .expect("highlight on local read");
    assert!(
        highlights
            .iter()
            .any(|h| h.kind == Some(DocumentHighlightKind::WRITE)),
        "the `let x` binding should be a WRITE highlight: {highlights:?}"
    );
    assert!(
        highlights
            .iter()
            .any(|h| h.kind == Some(DocumentHighlightKind::READ)),
        "the `x` use should be a READ highlight: {highlights:?}"
    );
}

#[test]
fn test_call_hierarchy_outgoing_and_incoming() {
    let src = "fn helper() : void { }\n\
               fn caller() : void { helper(); }\n\
               fn main() : void { caller(); }";
    let doc = doc_with(src);

    // Prepare on the `helper()` call site → the helper item.
    let helper_item = call_hierarchy::prepare(&doc, &uri(), pos_of(src, "helper();", 0))
        .expect("prepare resolves a function")
        .into_iter()
        .next()
        .expect("one item");
    assert_eq!(helper_item.name, "helper");

    // helper is called by caller.
    let incoming = call_hierarchy::incoming(&doc, &helper_item);
    assert!(
        incoming.iter().any(|c| c.from.name == "caller"),
        "helper's incoming calls should include caller: {incoming:?}"
    );

    // Prepare on the `caller()` call in main → the caller item, whose
    // outgoing calls reach helper.
    let caller_item = call_hierarchy::prepare(&doc, &uri(), pos_of(src, "caller();", 0))
        .expect("prepare resolves the call target")
        .into_iter()
        .next()
        .expect("one item");
    assert_eq!(caller_item.name, "caller");
    let outgoing = call_hierarchy::outgoing(&doc, &caller_item);
    assert!(
        outgoing.iter().any(|c| c.to.name == "helper"),
        "caller's outgoing calls should include helper: {outgoing:?}"
    );
}

#[test]
fn test_call_hierarchy_prepare_between_statements_resolves_the_enclosing_function() {
    let src = "fn helper() : void { }\n\
               fn caller() : void { helper(); }\n";
    let doc = doc_with(src);
    // One byte past the `;`, where no expression sits: the function whose
    // extent holds the cursor answers.
    let items = call_hierarchy::prepare(&doc, &uri(), pos_of(src, "helper(); }", 9))
        .expect("the cursor is inside `caller`");
    assert_eq!(items.first().map(|item| item.name.as_str()), Some("caller"));
}

#[test]
fn test_call_hierarchy_prepare_between_functions_resolves_nothing() {
    let src = "fn helper() : void { }\n\nfn caller() : void { helper(); }\n";
    let doc = doc_with(src);
    let gap = pos_of(src, "\n\nfn caller", 1);
    assert!(call_hierarchy::prepare(&doc, &uri(), gap).is_none());
}

#[test]
fn test_code_action_uses_structured_data_over_message() {
    use tower_lsp::lsp_types::{
        CodeActionContext, CodeActionOrCommand, CodeActionParams, Diagnostic, NumberOrString,
        PartialResultParams, TextDocumentIdentifier, WorkDoneProgressParams,
    };

    use axle_sema::{NameKind, SemanticErrorData};

    let src = "fn main() : void { let m = new HashMap<i32, i32>(); }";
    let doc = doc_with(src);
    // Empty message — only the structured payload names `HashMap`, so an
    // import action proves the data path (not message parsing) was used.
    let diag = Diagnostic {
        range: Range::new(Position::new(0, 31), Position::new(0, 38)),
        code: Some(NumberOrString::String("E0002".into())),
        message: String::new(),
        data: Some(
            serde_json::to_value(SemanticErrorData::UndefinedName {
                name: "HashMap".into(),
                kind: NameKind::Function,
            })
            .unwrap(),
        ),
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
        actions.iter().any(|a| matches!(
            a,
            CodeActionOrCommand::CodeAction(ca) if ca.title.contains("Import `HashMap`")
        )),
        "structured E0002 data should still yield an import action: {actions:?}"
    );
}

#[test]
fn test_hover_on_line_doc_comment_shows_description() {
    let src = "/// Doubles its argument.\n\
               /// @param n the input\n\
               fn dbl(n : i32) : i32 { return n + n; }\n\
               fn main() : void { let r = dbl(2); }";
    let doc = doc_with(src);
    let h = hover::hover_at(&doc, pos_of(src, "dbl(2", 1)).expect("hover on call");
    let text = match h.contents {
        HoverContents::Markup(m) => m.value,
        other => panic!("expected Markup, got {other:?}"),
    };
    assert!(
        text.contains("Doubles its argument."),
        "line-doc description missing from hover:\n{text}"
    );
    assert!(
        text.contains("the input"),
        "line-doc @param body missing from hover:\n{text}"
    );
}

#[test]
fn test_inlay_hint_anchors_with_equals_in_string_rhs() {
    let src = "fn main() : void { var s = \"a=b\"; }";
    let doc = doc_with(src);
    let hints =
        inlay_hints::hints_in_range(&doc, Range::new(Position::new(0, 0), Position::new(0, 100)));
    assert_eq!(hints.len(), 1, "one inferred-type hint expected: {hints:?}");
    let hint = &hints[0];
    // The hint anchors at the assignment `=`, before the string literal.
    let eq_col = src.find("= \"").expect("assignment") as u32;
    assert_eq!(
        hint.position.character, eq_col,
        "hint must anchor at the assignment `=`, not the one inside the string"
    );
}
