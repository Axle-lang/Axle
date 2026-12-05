//! Two methods of one class carry the span of the whole class, so the function
//! around a cursor is told apart by its body: the locals offered inside one
//! method are its own, never a sibling's.

use tower_lsp::lsp_types::Position;

use axle_lsp::analysis::analyze_once;
use axle_lsp::completion;
use axle_lsp::document::Document;

const PATH: &str = "/tmp/scratch.axle";

/// `alpha` lives in `first`, `beta` in `second`; line 5 sits in `first` after
/// `alpha`, line 9 in `second` after `beta`.
const TWO_METHODS: &str = "class Counter {\n  \
                           n : i32,\n  \
                           constructor() { self.n = 0; }\n  \
                           fn first(self) : i32 {\n    \
                           let alpha : i32 = 1;\n    \
                           return alpha;\n  \
                           }\n  \
                           fn second(self) : i32 {\n    \
                           let beta : i32 = 2;\n    \
                           \n    \
                           return beta;\n  \
                           }\n\
                           }\n";
const IN_FIRST: (u32, u32) = (5, 4);
const IN_SECOND: (u32, u32) = (9, 4);

fn labels_at(cursor: (u32, u32)) -> Vec<String> {
    let mut doc = Document::new(TWO_METHODS, 1);
    doc.report = Some(analyze_once(TWO_METHODS, PATH));
    completion::items(&doc, Position::new(cursor.0, cursor.1), false)
        .iter()
        .map(|item| item.label.clone())
        .collect()
}

#[test]
fn test_completion_in_second_method_offers_its_own_locals_not_the_first() {
    let names = labels_at(IN_SECOND);
    assert!(names.contains(&"beta".to_string()), "own local missing");
    assert!(
        !names.contains(&"alpha".to_string()),
        "a sibling method's local leaked"
    );
}

#[test]
fn test_completion_in_first_method_offers_its_own_local() {
    let names = labels_at(IN_FIRST);
    assert!(names.contains(&"alpha".to_string()));
    assert!(!names.contains(&"beta".to_string()));
}
