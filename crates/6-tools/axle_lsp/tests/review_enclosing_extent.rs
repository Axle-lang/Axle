//! A cursor between two functions of a cleanly parsed file belongs to neither:
//! the locals of the function above must not be offered there, while a
//! recovering parse keeps proposing them past a body it cut short.

use tower_lsp::lsp_types::{CompletionItem, Position};

use axle_lsp::analysis::analyze_once;
use axle_lsp::completion;
use axle_lsp::document::Document;

const PATH: &str = "/tmp/scratch.axle";

fn doc_with(src: &str) -> Document {
    let mut d = Document::new(src, 1);
    d.report = Some(analyze_once(src, PATH));
    d
}

fn labels(items: &[CompletionItem]) -> Vec<&str> {
    items.iter().map(|i| i.label.as_str()).collect()
}

#[test]
fn test_completion_between_functions_clean_parse_omits_previous_locals() {
    let src = "fn first(param : i32) : i32 {\n  let total : i32 = 1;\n  return total;\n}\n\n\nfn second() : i32 {\n  return 0;\n}\n";
    let doc = doc_with(src);
    let items = completion::items(&doc, Position::new(5, 0), false);
    let names = labels(&items);
    assert!(
        !names.contains(&"total"),
        "local of the function above leaked"
    );
    assert!(
        !names.contains(&"param"),
        "parameter of the function above leaked"
    );
}

#[test]
fn test_completion_inside_function_body_offers_earlier_locals() {
    let src = "fn first(param : i32) : i32 {\n  let total : i32 = 1;\n  \n  return total;\n}\n";
    let doc = doc_with(src);
    let items = completion::items(&doc, Position::new(2, 2), false);
    let names = labels(&items);
    assert!(names.contains(&"total"));
    assert!(names.contains(&"param"));
}
