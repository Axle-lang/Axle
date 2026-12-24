//! What the hover tests share: a program written once, asked about at a word.

use tower_lsp::lsp_types::{HoverContents, Position};

use axle_lsp::analysis::analyze_once;
use axle_lsp::document::Document;
use axle_lsp::hover;

/// A document holding `source`, analysed. The source must be valid: an answer read
/// off a broken program proves nothing about a good one.
pub fn analysed(source: &str) -> Document {
    let report = analyze_once(source, "/tmp/scratch.axle");
    assert!(
        report.is_clean(),
        "the sample must compile: {:?} {:?}",
        report.parse_errors,
        report.semantic_errors
    );
    let mut doc = Document::new(source, 1);
    doc.report = Some(report);
    doc
}

/// The hover on the last word of `place`, a piece of `source` found once in it.
/// Empty when there is none.
pub fn hover_on(source: &str, place: &str) -> String {
    assert_eq!(source.matches(place).count(), 1, "`{place}` must be unique");
    let start = source.find(place).expect("the place is in the source");
    let offset = start + place.len() - 1;
    let Some(hover) = hover::hover_at(&analysed(source), position_of(source, offset)) else {
        return String::new();
    };
    match hover.contents {
        HoverContents::Markup(markup) => markup.value,
        other => panic!("expected a markdown hover, got {other:?}"),
    }
}

/// The position of byte `offset` of an ASCII `source`.
fn position_of(source: &str, offset: usize) -> Position {
    let before = &source[..offset];
    let line = before.matches('\n').count();
    let column = offset - before.rfind('\n').map_or(0, |newline| newline + 1);
    Position::new(line as u32, column as u32)
}
