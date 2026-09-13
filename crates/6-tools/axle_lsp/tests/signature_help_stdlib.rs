//! Signature help for stdlib statics and codegen builtins.
//!
//! A `Console::println(` used to blank out: signature help only resolved
//! USER-class statics. A complete `Console::println("x")` lowers to a
//! `HirCallTarget::Builtin`, which the HIR callee resolver declines (no
//! `HirFunction` body); an incomplete one mid-edit, with no usable
//! analysis carrying a `Console` class, fell through the lexical
//! user-class resolver. Both are now rendered from the stdlib metadata
//! export, which carries the source parameter names + types.
//!
//! `Console::println`'s real embedded export is
//! `static fn println(s : string) : void` — a single parameter `s :
//! string` (the variadic / typed-print overloads route through the
//! codegen builtin and declare no extra params in the metadata), so its
//! popup shows exactly one parameter.

use tower_lsp::lsp_types::Position;

use axle_lsp::analysis::analyze_once;
use axle_lsp::document::Document;
use axle_lsp::signature_help;

const PATH: &str = "/tmp/scratch.axle";

/// Position of the byte just past the first occurrence of `needle`
/// (ASCII sources only — char count equals the UTF-16 column).
fn pos_after(source: &str, needle: &str) -> Position {
    let idx = source.find(needle).expect("needle present") + needle.len();
    let prefix = &source[..idx];
    let line = prefix.matches('\n').count() as u32;
    let col = prefix.rsplit('\n').next().unwrap().chars().count() as u32;
    Position::new(line, col)
}

#[test]
fn test_signature_at_stdlib_static_incomplete_shows_params() {
    // `Console::println(` mid-edit with no analysis yet — the parser formed
    // no `Call` node and no `Console` class is materialised, exactly the
    // state in which the popup used to blank out. The lexical fallback must
    // render the static's signature straight from the stdlib export.
    let src = "fn main() : void {\n  Console::println(\n}\n";
    let doc = Document::new(src, 1);

    let pos = pos_after(src, "Console::println(");
    let help = signature_help::signature_at(&doc, pos)
        .expect("a stdlib static must surface a signature from its export");
    let label = &help.signatures[0].label;
    assert!(
        label.contains("println"),
        "the signature should name println, got: {label}"
    );
    assert!(
        help.signatures[0]
            .parameters
            .as_ref()
            .is_some_and(|p| !p.is_empty()),
        "println exposes its `s : string` parameter, got: {label}"
    );
    assert_eq!(
        help.active_parameter,
        Some(0),
        "the first parameter is active right after the open paren"
    );
}

#[test]
fn test_signature_at_stdlib_static_after_comma_active_param() {
    // `Console::println("a", ` — one top-level comma before the cursor.
    // `println` declares a single parameter, so the raw active index (1) is
    // clamped to the last slot (0) and the popup still shows rather than
    // pointing past the end of the parameter list.
    let src = "fn main() : void {\n  Console::println(\"a\", \n}\n";
    let doc = Document::new(src, 1);

    let pos = pos_after(src, "Console::println(\"a\",");
    let help = signature_help::signature_at(&doc, pos)
        .expect("the popup must persist past a comma in a stdlib static call");
    assert_eq!(
        help.active_parameter,
        Some(0),
        "println is single-parameter, so the active index clamps to the last slot"
    );
}

#[test]
fn test_signature_at_stdlib_builtin_complete_shows_params() {
    // The complete `Console::println("x")` lowers to a codegen builtin — the
    // HIR callee resolver declines it (no `HirFunction` body), so the builtin
    // path must recover the export by the builtin's bare name and render it.
    let src = "fn main() : void {\n  Console::println(\"x\");\n}\n";
    let mut doc = Document::new(src, 1);
    doc.report = Some(analyze_once(src, PATH));

    let pos = pos_after(src, "Console::println(\"");
    let help = signature_help::signature_at(&doc, pos)
        .expect("a complete builtin call must surface a signature");
    let label = &help.signatures[0].label;
    assert!(
        label.contains("println(s: string)"),
        "the builtin signature should spell its parameter, got: {label}"
    );
    assert_eq!(
        help.active_parameter,
        Some(0),
        "the cursor sits in the first argument"
    );
}

#[test]
fn test_signature_at_user_static_still_works() {
    // Regression: a user-declared static must keep resolving through the
    // existing path (rendered with its `static fn` qualifier), not be
    // diverted to the export renderer.
    let src = "class Math {\n\
               \x20 static fn max(a : i32, b : i32) : i32 { return a; }\n\
               }\n\
               fn main() : void {\n\
               \x20 Math::max(\n\
               }\n";
    let mut doc = Document::new(src, 1);
    doc.report = Some(analyze_once(src, PATH));
    let clean = "class Math {\n\
                 \x20 static fn max(a : i32, b : i32) : i32 { return a; }\n\
                 }\n\
                 fn main() : void { let m = Math::max(1, 2); }\n";
    doc.last_good_analysis = analyze_once(clean, PATH).analysis;

    let pos = pos_after(src, "Math::max(");
    let help = signature_help::signature_at(&doc, pos)
        .expect("a user static must still resolve to its declaration");
    let label = &help.signatures[0].label;
    assert!(
        label.contains("max(a: i32, b: i32)"),
        "the user static should spell both parameters, got: {label}"
    );
}

#[test]
fn test_signature_at_unknown_static_none() {
    // `Unknown::nope(` names neither a user class nor a stdlib class — both
    // the user-class resolver and the export resolver must decline rather
    // than guess a signature.
    let src = "fn main() : void {\n  Unknown::nope(\n}\n";
    let mut doc = Document::new(src, 1);
    doc.report = Some(analyze_once(src, PATH));

    let pos = pos_after(src, "Unknown::nope(");
    assert!(
        signature_help::signature_at(&doc, pos).is_none(),
        "an unresolved scoped call must not produce a guessed signature"
    );
}
