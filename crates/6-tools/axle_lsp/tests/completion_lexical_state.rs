//! Completion is silent inside comments the lexer knows (block comments over
//! several lines included) and `new` is recognised as a whole word only.

use tower_lsp::lsp_types::Position;

use axle_lsp::analysis::analyze_once;
use axle_lsp::completion;
use axle_lsp::document::Document;

fn doc_with(src: &str) -> Document {
    let mut d = Document::new(src, 1);
    d.report = Some(analyze_once(src, "/tmp/scratch.axle"));
    d
}

/// Position just after the first occurrence of `needle`.
fn after(src: &str, needle: &str) -> Position {
    let end = src.find(needle).expect("needle present") + needle.len();
    let before = &src[..end];
    let line = before.matches('\n').count() as u32;
    let col = before.rsplit('\n').next().map_or(0, str::len) as u32;
    Position::new(line, col)
}

#[test]
fn test_member_completion_inside_block_comment_line_is_empty() {
    let src = "fn main() : void {\n/** the point.\n * see p.\n */\nlet p = 1;\n}";
    let doc = doc_with(src);
    let items = completion::items(&doc, after(src, "see p."), false);
    assert!(items.is_empty(), "no completion in prose: {items:?}");
}

#[test]
fn test_identifier_ending_in_new_is_not_after_new() {
    let src = "fn main() : void {\nlet renew = 1;\nrenew \n}";
    let doc = doc_with(src);
    let items = completion::items(&doc, after(src, "\nrenew "), false);
    assert!(
        items.iter().any(|i| i.label == "let"),
        "`renew ` is a bare identifier position (keywords offered), not the constructible-types list of `new `"
    );
}
