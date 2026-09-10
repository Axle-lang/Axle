//! `textDocument/inlayHint` — exact position/kind/label for the inferred-
//! `let` type hint and call-site parameter-name hints, plus the viewport
//! range filter that keeps a long file's hint count bounded to what's
//! actually visible.

use tower_lsp::lsp_types::{InlayHint, InlayHintKind, InlayHintLabel, Position, Range};

use axle_lsp::analysis::analyze_once;
use axle_lsp::document::Document;
use axle_lsp::inlay_hints::hints_in_range;

const PATH: &str = "/tmp/scratch.axle";

fn doc_with(src: &str) -> Document {
    let mut d = Document::new(src, 1);
    d.report = Some(analyze_once(src, PATH));
    d
}

fn full_range() -> Range {
    Range::new(Position::new(0, 0), Position::new(100, 0))
}

/// The plain-string payload of an inlay hint's label, or `None` for the
/// (unused here) `LabelPart` sequence form.
fn label_str(h: &InlayHint) -> Option<&str> {
    match &h.label {
        InlayHintLabel::String(s) => Some(s.as_str()),
        InlayHintLabel::LabelParts(_) => None,
    }
}

#[test]
fn test_inlay_hints_full_source_exact_set() {
    // `add`'s signature declares `a`, `b`; `main` declares an inferred
    // `let x` and calls `add(x, 2)` — exactly 3 hints: one TYPE hint on
    // `let x`, two PARAMETER hints on the call.
    let src = "fn add(a : i32, b : i32) : i32 { return a + b; }\nfn main() : void { let x = 1; add(x, 2); }\n";
    let doc = doc_with(src);
    let hints = hints_in_range(&doc, full_range());
    assert_eq!(hints.len(), 3, "unexpected hint set: {hints:?}");

    let type_hint = hints
        .iter()
        .find(|h| h.kind == Some(InlayHintKind::TYPE))
        .expect("a TYPE hint on the inferred `let x`");
    assert_eq!(
        type_hint.position,
        Position::new(1, 25),
        "anchored just before the `=`"
    );
    assert_eq!(label_str(type_hint), Some(": i32 "));

    let mut param_hints: Vec<_> = hints
        .iter()
        .filter(|h| h.kind == Some(InlayHintKind::PARAMETER))
        .collect();
    param_hints.sort_by_key(|h| h.position.character);
    assert_eq!(param_hints.len(), 2, "one PARAMETER hint per call argument");
    assert_eq!(param_hints[0].position, Position::new(1, 34));
    assert_eq!(label_str(param_hints[0]), Some("a:"));
    assert_eq!(param_hints[1].position, Position::new(1, 37));
    assert_eq!(label_str(param_hints[1]), Some("b:"));
}

#[test]
fn test_inlay_hints_annotated_let_gets_no_type_hint() {
    // `let x : i32 = 1;` already spells its type — no TYPE hint anywhere,
    // since it would just echo the annotation already on screen.
    let src = "fn main() : void { let x : i32 = 1; }";
    let doc = doc_with(src);
    let hints = hints_in_range(&doc, full_range());
    assert!(
        hints.is_empty(),
        "an explicitly-typed declaration must get no inlay hint: {hints:?}"
    );
}

#[test]
fn test_inlay_hints_respect_narrow_viewport() {
    // A viewport covering only line 0 (the `add` declaration, which has no
    // hints of its own) must exclude line 1's `let x` / call-site hints —
    // scrolling a long file must not pull in hints outside what's visible.
    let src = "fn add(a : i32, b : i32) : i32 { return a + b; }\nfn main() : void { let x = 1; add(x, 2); }\n";
    let doc = doc_with(src);
    let narrow = Range::new(Position::new(0, 0), Position::new(0, 50));
    let hints = hints_in_range(&doc, narrow);
    assert!(
        hints.is_empty(),
        "hints outside the requested viewport must not be returned: {hints:?}"
    );
    // Sanity: the same document's full range does carry hints, so the
    // narrow result above is a real filter, not an empty-analysis fluke.
    assert!(!hints_in_range(&doc, full_range()).is_empty());
}
