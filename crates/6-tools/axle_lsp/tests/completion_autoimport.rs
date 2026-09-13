//! Auto-import-on-accept completion tests.
//!
//! Accepting a stdlib symbol that isn't prelude-auto-visible and isn't
//! already imported must both insert the name AND add the `use` line
//! (Java-style), carried as the item's `additionalTextEdits`. This holds
//! uniformly across bare-identifier, type, and `new` positions, and the
//! edit is suppressed once the symbol is already in scope.

use tower_lsp::lsp_types::{CompletionItem, Position};

use axle_lsp::analysis::analyze_once;
use axle_lsp::completion;
use axle_lsp::document::Document;

const PATH: &str = "/tmp/scratch.axle";

fn doc_with(source: &str) -> Document {
    let mut d = Document::new(source, 1);
    d.report = Some(analyze_once(source, PATH));
    d
}

/// `Position` just past the first occurrence of `needle` (ASCII sources
/// only — char count equals the UTF-16 column).
fn pos_after(source: &str, needle: &str) -> Position {
    let idx = source.find(needle).expect("needle present") + needle.len();
    let prefix = &source[..idx];
    let line = prefix.matches('\n').count() as u32;
    let col = prefix.rsplit('\n').next().unwrap().chars().count() as u32;
    Position::new(line, col)
}

fn find<'a>(items: &'a [CompletionItem], label: &str) -> &'a CompletionItem {
    items
        .iter()
        .find(|i| i.label == label)
        .unwrap_or_else(|| panic!("`{label}` must be offered"))
}

/// The `use` line an item inserts on accept, if it carries one.
fn import_text(item: &CompletionItem) -> Option<String> {
    item.additional_text_edits
        .as_ref()
        .and_then(|edits| edits.first())
        .map(|edit| edit.new_text.clone())
}

#[test]
fn test_completion_stdlib_class_bare_carries_auto_import() {
    let src = "fn main() : void {  }\n";
    let doc = doc_with(src);
    let items = completion::items(&doc, Position::new(0, 0), false);
    let hm = find(&items, "HashMap");
    let text = import_text(hm).expect("HashMap must carry an auto-import edit when not imported");
    assert!(
        text.starts_with("use ") && text.contains("::HashMap;"),
        "auto-import must add a well-formed use line: {text:?}"
    );
}

#[test]
fn test_completion_stdlib_class_skips_import_when_already_present() {
    // The leaf name is already bound, so accepting it must not stack a
    // duplicate `use` line.
    let src = "use std::collections::hashmap::HashMap;\nfn main() : void {  }\n";
    let doc = doc_with(src);
    let items = completion::items(&doc, Position::new(1, 18), false);
    let hm = find(&items, "HashMap");
    assert!(
        import_text(hm).is_none(),
        "an already-imported HashMap must not carry a duplicate auto-import edit"
    );
}

#[test]
fn test_completion_stdlib_class_type_position_carries_auto_import() {
    // In `: T` position the same symbol must still bring its `use`. (Even
    // were the cursor classified as a bare identifier, the bare path now
    // auto-imports too, so this asserts the behaviour either way.)
    let src = "fn main() : void { let v : X }\n";
    let doc = doc_with(src);
    let items = completion::items(&doc, pos_after(src, "let v : "), false);
    let hm = find(&items, "HashMap");
    assert!(
        import_text(hm).is_some(),
        "a stdlib type completed in `: T` position must auto-import"
    );
}

#[test]
fn test_completion_auto_import_edits_are_well_formed_use_lines() {
    let src = "fn main() : void {  }\n";
    let doc = doc_with(src);
    let items = completion::items(&doc, Position::new(0, 0), false);
    let mut seen = 0;
    for item in &items {
        if let Some(text) = import_text(item) {
            seen += 1;
            assert!(
                text.starts_with("use ") && text.trim_end().ends_with(';'),
                "an auto-import edit must be a use line ending in `;`: {text:?}"
            );
            assert!(
                text.contains("::"),
                "an auto-import use line must be a qualified path: {text:?}"
            );
        }
    }
    assert!(
        seen > 0,
        "the stdlib surface must offer at least one auto-import completion"
    );
}
