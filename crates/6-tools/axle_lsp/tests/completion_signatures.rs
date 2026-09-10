//! Completion signature-surfacing integration tests.
//!
//! Lock in the three "surface the signature" behaviours of
//! `completion::items` / `completion::resolve`: a function-like item shows
//! its return type inline via `labelDetails`, a snippet-enabled call
//! carries the `editor.action.triggerParameterHints` client command so
//! signature help auto-pops, and a doc-bearing stdlib item ships its
//! documentation lazily (a compact `data` descriptor up front, the markup
//! filled in on `completionItem/resolve`).

use tower_lsp::lsp_types::{CompletionItem, Position};

use axle_lsp::analysis::analyze_once;
use axle_lsp::completion;
use axle_lsp::document::Document;

const PATH: &str = "/tmp/scratch.axle";

/// A `Document` carrying a one-shot analysis of `source`.
fn doc_with(source: &str) -> Document {
    let mut d = Document::new(source, 1);
    d.report = Some(analyze_once(source, PATH));
    d
}

/// Locate the completion item whose label is `label`, failing loudly when
/// the expected symbol is not offered at all.
fn item_labelled<'a>(items: &'a [CompletionItem], label: &str) -> &'a CompletionItem {
    items
        .iter()
        .find(|i| i.label == label)
        .unwrap_or_else(|| panic!("`{label}` must be offered"))
}

#[test]
fn test_completion_user_function_label_detail_shows_return_type() {
    let src = "fn make() : i64 { return 1; }\n\
               fn main() : void { let r : i64 = make(); }";
    let doc = doc_with(src);
    // Bare-identifier context: the user function `make` is offered with its
    // return type inline, so the popup reads `make() : i64`.
    let items = completion::items(&doc, Position::new(0, 0), true);
    let make = item_labelled(&items, "make");
    let detail = make
        .label_details
        .as_ref()
        .and_then(|d| d.detail.as_ref())
        .expect("a function completion must carry a label detail");
    assert!(
        detail.contains(": i64"),
        "the label detail must spell the return type inline: {detail:?}"
    );
}

#[test]
fn test_completion_call_snippet_carries_trigger_parameter_hints_command() {
    let src = "fn add(a : i32, b : i32) : i32 { return a; }\n\
               fn main() : void { let r : i32 = add(1, 2); }";
    let doc = doc_with(src);
    let items = completion::items(&doc, Position::new(0, 0), true);
    let add = item_labelled(&items, "add");
    let cmd = add
        .command
        .as_ref()
        .expect("a snippet-enabled call must carry a parameter-hints command");
    assert_eq!(
        cmd.command, "editor.action.triggerParameterHints",
        "the call command must auto-pop signature help: {cmd:?}"
    );
}

#[test]
fn test_completion_call_snippet_disabled_still_triggers_parameter_hints() {
    let src = "fn add(a : i32, b : i32) : i32 { return a; }\n\
               fn main() : void { let r : i32 = add(1, 2); }";
    let doc = doc_with(src);
    // No snippet support → a bare-name insert with no `${…}` tab stops, but
    // the parameter-hints command is still attached so a non-snippet client
    // surfaces the signature once the editor's auto-bracket opens the call.
    let items = completion::items(&doc, Position::new(0, 0), false);
    let add = item_labelled(&items, "add");
    assert!(
        add.insert_text_format.is_none(),
        "a no-snippet client must not get a snippet insert: {add:?}"
    );
    let cmd = add
        .command
        .as_ref()
        .expect("the parameter-hints command must be attached regardless of snippet support");
    assert_eq!(
        cmd.command, "editor.action.triggerParameterHints",
        "the call command must auto-pop signature help: {cmd:?}"
    );
}

#[test]
fn test_completion_stdlib_item_defers_documentation_until_resolve() {
    let src = "fn main() : void { }";
    let doc = doc_with(src);
    let items = completion::items(&doc, Position::new(0, 0), true);
    // Only doc-bearing stdlib items ship a `data` descriptor; user symbols,
    // keywords and snippets do not.
    let lazy: Vec<&CompletionItem> = items.iter().filter(|i| i.data.is_some()).collect();
    assert!(
        !lazy.is_empty(),
        "stdlib completions must ship a lazy `data` descriptor"
    );
    for i in &lazy {
        assert!(
            i.documentation.is_none(),
            "a lazy item must not ship documentation upfront: {}",
            i.label
        );
    }
}

#[test]
fn test_completion_resolve_fills_documentation_from_data() {
    let src = "fn main() : void { }";
    let doc = doc_with(src);
    let items = completion::items(&doc, Position::new(0, 0), true);
    // At least one documented stdlib symbol must round-trip: `data` in,
    // `documentation` out after the resolve call.
    let filled = items
        .into_iter()
        .filter(|i| i.data.is_some())
        .find_map(|i| completion::resolve(i).documentation);
    assert!(
        filled.is_some(),
        "completionItem/resolve must fill documentation for a documented stdlib symbol"
    );
}

#[test]
fn test_completion_resolve_without_data_returns_item_unchanged() {
    // A keyword item carries no `data`; resolve must leave it untouched and
    // never panic.
    let item = CompletionItem {
        label: "while".into(),
        ..Default::default()
    };
    let resolved = completion::resolve(item.clone());
    assert_eq!(resolved.label, item.label);
    assert!(resolved.documentation.is_none());
}
