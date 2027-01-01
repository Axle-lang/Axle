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

/// The parameter hints of `src`, each as the text it stands before and its label.
fn parameter_hints(src: &str) -> Vec<(String, String)> {
    let doc = doc_with(src);
    hints_in_range(&doc, full_range())
        .iter()
        .filter(|hint| hint.kind == Some(InlayHintKind::PARAMETER))
        .map(|hint| {
            let line = src
                .lines()
                .nth(hint.position.line as usize)
                .expect("the line");
            let rest = &line[hint.position.character as usize..];
            let word = rest.split([',', ')', ' ']).next().expect("a word");
            let label = label_str(hint).expect("a plain label");
            (word.to_string(), label.to_string())
        })
        .collect()
}

const TANK: &str = "\
struct Tank { level : i32 }
class Pump {
    v : i32;
    Pump() { self.v = 0; }
    pub static fn run(tank : Tank, mut port : Tank, speed : i32) : i32 { return speed; }
}
";

/// A static method has no receiver, so its first argument fills its first parameter.
#[test]
fn test_parameter_hints_a_static_method_names_each_argument_by_its_own_slot() {
    let src = format!(
        "{TANK}fn main() : i32 {{ let a = Tank {{ level: 1 }}; var b = Tank {{ level: 2 }}; return Pump::run(a, mut b, 3); }}\n"
    );
    assert_eq!(
        parameter_hints(&src),
        [
            ("a".to_string(), "tank:".to_string()),
            ("mut".to_string(), "port:".to_string()),
            ("3".to_string(), "speed:".to_string()),
        ]
    );
}

/// A label that repeats the argument says nothing; a longer expression that only
/// ends on the same word still gets one.
#[test]
fn test_parameter_hints_an_argument_spelled_like_its_parameter_gets_none() {
    let src = "\
struct Gauge { level : i32 }
fn show(level : i32, port : i32) : i32 { return level + port; }
fn main() : i32 {
    let level = 1;
    let g = Gauge { level: 2 };
    return show(level, 8) + show(g.level, 9) + show(1 + level, 7);
}
";
    assert_eq!(
        parameter_hints(src),
        [
            ("8".to_string(), "port:".to_string()),
            ("9".to_string(), "port:".to_string()),
            ("1".to_string(), "level:".to_string()),
            ("7".to_string(), "port:".to_string()),
        ]
    );
}

/// The error at the name says what is wrong; a label of its placeholder type would
/// not.
#[test]
fn test_type_hints_a_type_the_compiler_could_not_resolve_gets_none() {
    let doc = doc_with("fn main() : void { let x = absent(); }");
    assert!(hints_in_range(&doc, full_range()).is_empty());
}
