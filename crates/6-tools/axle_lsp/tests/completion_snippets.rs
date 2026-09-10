//! Completion-snippet integration tests.
//!
//! Lock in the call-snippet behaviour of `completion::items`: a
//! function / method / static is offered as a `name(${1:p})$0` tab-stop
//! snippet when the client advertises snippet support, and as a plain
//! label otherwise. Also guards that `Class::` static completion survives
//! a mid-edit parse error via the retained last-good analysis.

use tower_lsp::lsp_types::{InsertTextFormat, Position};

use axle_lsp::analysis::analyze_once;
use axle_lsp::completion;
use axle_lsp::document::Document;

const PATH: &str = "/tmp/scratch.axle";

/// A `Document` carrying a one-shot analysis of `source`, mirroring the
/// handler-level harness in `handlers.rs`.
fn doc_with(source: &str) -> Document {
    let mut d = Document::new(source, 1);
    d.report = Some(analyze_once(source, PATH));
    d
}

/// `Position` just past the first occurrence of `needle` in `source`
/// (ASCII sources only — char count equals the UTF-16 column).
fn pos_after(source: &str, needle: &str) -> Position {
    let idx = source.find(needle).expect("needle present") + needle.len();
    let prefix = &source[..idx];
    let line = prefix.matches('\n').count() as u32;
    let col = prefix.rsplit('\n').next().unwrap().chars().count() as u32;
    Position::new(line, col)
}

/// Locate the completion item whose label is `label`, failing loudly when
/// the expected symbol is not offered at all.
fn item_labelled<'a>(
    items: &'a [tower_lsp::lsp_types::CompletionItem],
    label: &str,
) -> &'a tower_lsp::lsp_types::CompletionItem {
    items
        .iter()
        .find(|i| i.label == label)
        .unwrap_or_else(|| panic!("`{label}` must be offered; got {:?}", labels(items)))
}

fn labels(items: &[tower_lsp::lsp_types::CompletionItem]) -> Vec<&str> {
    items.iter().map(|i| i.label.as_str()).collect()
}

#[test]
fn test_completion_user_function_emits_call_snippet() {
    let src = "fn add(a : i32, b : i32) : i32 { return a; }\n\
               fn main() : void { let r : i32 = add(1, 2); }";
    let doc = doc_with(src);
    // Bare-identifier context at the start of the file: the user function
    // `add` is offered with snippets enabled.
    let items = completion::items(&doc, Position::new(0, 0), true);
    let add = item_labelled(&items, "add");
    assert_eq!(
        add.insert_text_format,
        Some(InsertTextFormat::SNIPPET),
        "an enabled-snippet client must get a SNIPPET-format insert for `add`"
    );
    let text = add
        .insert_text
        .as_deref()
        .expect("snippet item must carry an insert_text body");
    assert!(
        text.contains("${1:a}") && text.contains("${2:b}") && text.contains("$0"),
        "the call snippet must place a tab stop per parameter and a final `$0`: {text:?}"
    );
}

#[test]
fn test_completion_snippet_absent_when_disabled() {
    let src = "fn add(a : i32, b : i32) : i32 { return a; }\n\
               fn main() : void { let r : i32 = add(1, 2); }";
    let doc = doc_with(src);
    // Same position, but the client cannot render snippets → label-only.
    let items = completion::items(&doc, Position::new(0, 0), false);
    let add = item_labelled(&items, "add");
    assert_eq!(
        add.insert_text_format, None,
        "a no-snippet client must get a plain label insert (no SNIPPET format): {add:?}"
    );
}

#[test]
fn test_completion_static_method_emits_call_snippet() {
    let src = "class Box { static fn make(seed : i32) : i32 { return seed; } }\n\
               fn main() : void { let m : i32 = Box::make(1); }";
    let doc = doc_with(src);
    let items = completion::items(&doc, pos_after(src, "let m : i32 = Box::"), true);
    let make = item_labelled(&items, "make");
    assert_eq!(
        make.insert_text_format,
        Some(InsertTextFormat::SNIPPET),
        "a static method offered on `Box::` must be a call snippet under snippet support"
    );
    let text = make
        .insert_text
        .as_deref()
        .expect("static-method snippet must carry an insert_text body");
    assert!(
        text.contains("${1:seed}") && text.contains("$0"),
        "the static-call snippet must tab-stop the `seed` parameter: {text:?}"
    );
}

#[test]
fn test_completion_scoped_survives_parse_error() {
    // A valid file, then a broken edit that drops `main`'s closing brace.
    // Recovering lex/parse keeps the `Box` class in the partial HIR even
    // though the edit doesn't parse cleanly, so `Box::` keeps proposing
    // its static method.
    let valid = "class Box { static fn make() : i32 { return 1; } }\n\
                 fn main() : void { let m : i32 = Box::make(); }\n";
    let broken = "class Box { static fn make() : i32 { return 1; } }\n\
                  fn main() : void { let m : i32 = Box::\n";
    let mut doc = doc_with(valid);
    // Retain the good analysis, then drive the document into a parse-broken
    // state the way `didChange` does (full sync clears `report`, keeps the
    // last-good analysis).
    doc.last_good_analysis = doc.report.as_ref().and_then(|r| r.analysis.clone());
    doc.replace_all(broken, 2);
    doc.report = Some(analyze_once(broken, PATH));
    assert!(
        doc.report
            .as_ref()
            .and_then(|r| r.analysis.as_ref())
            .is_some(),
        "recovering lowering must keep a partial analysis through the parse error"
    );
    let items = completion::items(&doc, pos_after(broken, "Box::"), false);
    assert!(
        labels(&items).contains(&"make"),
        "`Box::` must still propose the static method through the parse error: {:?}",
        labels(&items)
    );
}
