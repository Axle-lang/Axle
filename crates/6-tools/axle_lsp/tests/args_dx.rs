//! Argument-DX integration tests: signature help on an incomplete call
//! and parameter-name inlay hints on a well-formed call — both inside a
//! deliberately broken buffer, the state in which a user most wants the
//! help. The handlers must keep working off the recovered / last-good
//! analysis rather than blanking out.

use tower_lsp::lsp_types::{InlayHintKind, InlayHintLabel, Position, Range};

use axle_lsp::analysis::analyze_once;
use axle_lsp::document::Document;
use axle_lsp::{inlay_hints, signature_help};

const PATH: &str = "/tmp/scratch.axle";

/// Position of the byte just past the first occurrence of `needle` in
/// `source` (ASCII sources only — char count equals the UTF-16 column).
fn pos_after(source: &str, needle: &str) -> Position {
    let idx = source.find(needle).expect("needle present") + needle.len();
    let prefix = &source[..idx];
    let line = prefix.matches('\n').count() as u32;
    let col = prefix.rsplit('\n').next().unwrap().chars().count() as u32;
    Position::new(line, col)
}

fn label_string(label: &InlayHintLabel) -> String {
    match label {
        InlayHintLabel::String(s) => s.clone(),
        InlayHintLabel::LabelParts(_) => String::new(),
    }
}

#[test]
fn test_signature_at_unterminated_call_highlights_active_parameter() {
    // `foo(1,` never closes — the parser forms no `Call` node, so the
    // lexical fallback must still surface `foo`'s signature with the
    // second parameter active (one top-level comma before the cursor).
    let src = "fn foo(a : i32, b : i32) : i32 { return a + b; }\n\
               fn main() : void {\n\
               \x20 let r = foo(1,\n\
               }\n";
    let mut doc = Document::new(src, 1);
    doc.report = Some(analyze_once(src, PATH));
    // A clean variant guarantees the name `foo` is resolvable even if
    // recovery left `report.analysis` without it.
    let clean = "fn foo(a : i32, b : i32) : i32 { return a + b; }\n\
                 fn main() : void { let r = foo(1, 2); }\n";
    doc.last_good_analysis = analyze_once(clean, PATH).analysis;

    // Cursor immediately after the `,` of `foo(1,`.
    let pos = pos_after(src, "foo(1,");
    let help = signature_help::signature_at(&doc, pos)
        .expect("signature help must appear on an unterminated call");
    assert_eq!(
        help.active_parameter,
        Some(1),
        "the second argument should be active after one comma"
    );
    let label = &help.signatures[0].label;
    assert!(
        label.contains("foo(a: i32, b: i32)"),
        "signature should spell both parameters, got: {label}"
    );
}

#[test]
fn test_signature_at_incomplete_method_call_shows_method_params() {
    // `m.move(` never closes — the parser forms no `Call` node, so the
    // lexical method path must resolve `m`'s type, find `move` on it, and
    // surface the method signature with the receiver excluded.
    let src = "class Mover {\n\
               \x20 x : i32,\n\
               \x20 constructor() { self.x = 0; }\n\
               \x20 fn move(mut self, dx : i32, dy : i32) : void { self.x = dx + dy; }\n\
               }\n\
               fn main() : void {\n\
               \x20 let m : Mover = new Mover();\n\
               \x20 m.move(\n\
               }\n";
    let mut doc = Document::new(src, 1);
    doc.report = Some(analyze_once(src, PATH));
    // A clean variant guarantees `Mover` / `move` resolve even if recovery
    // on the broken buffer dropped them.
    let clean = "class Mover {\n\
                 \x20 x : i32,\n\
                 \x20 constructor() { self.x = 0; }\n\
                 \x20 fn move(mut self, dx : i32, dy : i32) : void { self.x = dx + dy; }\n\
                 }\n\
                 fn main() : void { let m : Mover = new Mover(); m.move(1, 2); }\n";
    doc.last_good_analysis = analyze_once(clean, PATH).analysis;

    // Cursor immediately after the `(` of `m.move(`.
    let pos = pos_after(src, "m.move(");
    let help = signature_help::signature_at(&doc, pos)
        .expect("signature help must appear on an incomplete method call");
    let label = &help.signatures[0].label;
    assert!(
        label.contains("move(dx: i32, dy: i32)"),
        "the method signature should spell the user params and exclude the receiver, got: {label}"
    );
    assert_eq!(
        help.active_parameter,
        Some(0),
        "the first parameter is active right after the open paren"
    );
}

#[test]
fn test_signature_at_static_call_shows_static_params() {
    // `Math::max(` never closes — the parser forms no `Call` node, so the
    // lexical scoped path must resolve the `Math` class, find the `static
    // fn max` on it, and surface the signature with the first param active.
    let src = "class Math {\n\
               \x20 static fn max(a : i32, b : i32) : i32 { return a; }\n\
               }\n\
               fn main() : void {\n\
               \x20 let m = Math::max(\n\
               }\n";
    let mut doc = Document::new(src, 1);
    doc.report = Some(analyze_once(src, PATH));
    // A clean variant guarantees `Math` / `max` resolve even if recovery on
    // the broken buffer dropped them.
    let clean = "class Math {\n\
                 \x20 static fn max(a : i32, b : i32) : i32 { return a; }\n\
                 }\n\
                 fn main() : void { let m = Math::max(1, 2); }\n";
    doc.last_good_analysis = analyze_once(clean, PATH).analysis;

    // Cursor immediately after the `(` of `Math::max(`.
    let pos = pos_after(src, "Math::max(");
    let help = signature_help::signature_at(&doc, pos)
        .expect("signature help must appear on an incomplete static call");
    let label = &help.signatures[0].label;
    assert!(
        label.contains("max(a: i32, b: i32)"),
        "the static signature should spell both parameters, got: {label}"
    );
    assert_eq!(
        help.active_parameter,
        Some(0),
        "the first parameter is active right after the open paren"
    );
}

#[test]
fn test_signature_at_static_call_after_comma_highlights_second_parameter() {
    // `Math::max(1,` — one top-level comma before the cursor, so the second
    // parameter must be the active one on the scoped path.
    let src = "class Math {\n\
               \x20 static fn max(a : i32, b : i32) : i32 { return a; }\n\
               }\n\
               fn main() : void {\n\
               \x20 let m = Math::max(1, \n\
               }\n";
    let mut doc = Document::new(src, 1);
    doc.report = Some(analyze_once(src, PATH));
    let clean = "class Math {\n\
                 \x20 static fn max(a : i32, b : i32) : i32 { return a; }\n\
                 }\n\
                 fn main() : void { let m = Math::max(1, 2); }\n";
    doc.last_good_analysis = analyze_once(clean, PATH).analysis;

    let pos = pos_after(src, "Math::max(1,");
    let help = signature_help::signature_at(&doc, pos)
        .expect("signature help must appear on an incomplete static call");
    assert_eq!(
        help.active_parameter,
        Some(1),
        "the second argument should be active after one comma"
    );
}

#[test]
fn test_signature_at_unknown_static_call_returns_none() {
    // `Unknown::nope(` names no defined class — the scoped path must decline
    // rather than guess a signature.
    let src = "fn main() : void {\n\
               \x20 let m = Unknown::nope(\n\
               }\n";
    let mut doc = Document::new(src, 1);
    doc.report = Some(analyze_once(src, PATH));

    let pos = pos_after(src, "Unknown::nope(");
    assert!(
        signature_help::signature_at(&doc, pos).is_none(),
        "an unresolved scoped call must not produce a guessed signature"
    );
}

#[test]
fn test_hints_in_range_partial_call_labels_present_arguments() {
    // `add(1)` is an arity mismatch — a semantic error — but it still
    // parses, so the call survives in the recovered HIR with one argument.
    // The overlapping prefix must still get its `a:` hint, not go blank.
    let src = "fn add(a : i32, b : i32) : i32 { return a + b; }\n\
               fn main() : void {\n\
               \x20 let r = add(1);\n\
               }\n";
    let mut doc = Document::new(src, 1);
    doc.report = Some(analyze_once(src, PATH));

    let range = Range::new(Position::new(0, 0), Position::new(100, 0));
    let hints = inlay_hints::hints_in_range(&doc, range);
    let params: Vec<String> = hints
        .iter()
        .filter(|h| h.kind == Some(InlayHintKind::PARAMETER))
        .map(|h| label_string(&h.label))
        .collect();
    assert_eq!(
        params,
        vec!["a:".to_string()],
        "a partial call should label only the argument it actually has, got: {params:?}"
    );
}

#[test]
fn test_hints_in_range_well_formed_call_emits_parameter_names() {
    // `undefined_here` is unbound → a semantic error, so the buffer is
    // broken but still parses (offsets stay accurate). The well-formed
    // `add(10, 20)` call elsewhere must carry `a:` / `b:` parameter hints.
    let src = "fn add(a : i32, b : i32) : i32 { return a + b; }\n\
               fn main() : void {\n\
               \x20 let bad = undefined_here;\n\
               \x20 let r = add(10, 20);\n\
               }\n";
    let mut doc = Document::new(src, 1);
    doc.report = Some(analyze_once(src, PATH));

    let range = Range::new(Position::new(0, 0), Position::new(100, 0));
    let hints = inlay_hints::hints_in_range(&doc, range);
    let params: Vec<String> = hints
        .iter()
        .filter(|h| h.kind == Some(InlayHintKind::PARAMETER))
        .map(|h| label_string(&h.label))
        .collect();
    assert!(
        params.contains(&"a:".to_string()) && params.contains(&"b:".to_string()),
        "expected `a:` and `b:` parameter hints, got: {params:?}"
    );
}

#[test]
fn test_hints_in_range_instance_method_skips_receiver_and_names_args() {
    // An instance-method call prepends the receiver into `args[0]`; the
    // collector must skip exactly that receiver so the two user arguments
    // get `dx:` / `dy:` hints and the receiver is never mislabelled.
    let src = "class Box {\n\
               \x20 v : i32,\n\
               \x20 constructor() { self.v = 0; }\n\
               \x20 pub fn put(mut self, dx : i32, dy : i32) : void { self.v = dx + dy; }\n\
               }\n\
               fn main() : void {\n\
               \x20 let x : Box = new Box();\n\
               \x20 x.put(1, 2);\n\
               }\n";
    let mut doc = Document::new(src, 1);
    doc.report = Some(analyze_once(src, PATH));

    let range = Range::new(Position::new(0, 0), Position::new(100, 0));
    let hints = inlay_hints::hints_in_range(&doc, range);
    let params: Vec<String> = hints
        .iter()
        .filter(|h| h.kind == Some(InlayHintKind::PARAMETER))
        .map(|h| label_string(&h.label))
        .collect();
    assert_eq!(
        params,
        vec!["dx:".to_string(), "dy:".to_string()],
        "instance-method call should name its two user args and skip the receiver, got: {params:?}"
    );
}
