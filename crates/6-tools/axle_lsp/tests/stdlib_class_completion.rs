//! Stdlib-class IDE surface: the constructor signature popup for `new Socket(`,
//! no FFI-symbol leak in member completion, and a freshly-declared local
//! surfacing in completion even against a slightly-stale analysis.

use tower_lsp::lsp_types::{Position, SignatureHelp};

use axle_lsp::analysis::analyze_once;
use axle_lsp::document::Document;
use axle_lsp::{completion, signature_help};

const PATH: &str = "/tmp/scratch.axle";

fn doc_with(src: &str) -> Document {
    let mut d = Document::new(src, 1);
    d.report = Some(analyze_once(src, PATH));
    d
}

fn pos_after(src: &str, needle: &str) -> Position {
    let idx = src.find(needle).expect("needle present") + needle.len();
    let prefix = &src[..idx];
    let line = prefix.matches('\n').count() as u32;
    let col = prefix.rsplit('\n').next().unwrap().chars().count() as u32;
    Position::new(line, col)
}

fn sig_label(help: &SignatureHelp) -> String {
    help.signatures
        .first()
        .map(|s| s.label.clone())
        .unwrap_or_default()
}

#[test]
fn test_signature_at_stdlib_ctor_shows_param_types() {
    // `Socket`'s ctor is `constructor(host : string, port : i32)`; its synthetic
    // ctor is FFI-named, so the popup is recovered from the stdlib metadata's
    // `ctor_params`.
    let src = "use std::net::Socket;\nfn main() : void { new Socket( }\n";
    let doc = doc_with(src);
    let help = signature_help::signature_at(&doc, pos_after(src, "new Socket("))
        .expect("new Socket( must show a constructor signature");
    let label = sig_label(&help);
    assert!(
        label.contains("string") && label.contains("i32"),
        "the ctor popup must show the parameter types (string, i32): {label:?}"
    );
}

#[test]
fn test_signature_at_stdlib_ctor_shows_param_names_and_docs() {
    // `Socket`'s ctor is `constructor(host : string, port : i32)` with a
    // `/** … @param host … @param port … */` doc. The popup must surface the
    // real names (not `p1`/`p2`) and carry the `@param` descriptions.
    let src = "use std::net::Socket;\nfn main() : void { new Socket( }\n";
    let doc = doc_with(src);
    let help = signature_help::signature_at(&doc, pos_after(src, "new Socket("))
        .expect("new Socket( must show a constructor signature");
    let label = sig_label(&help);
    assert!(
        label.contains("host: string") && label.contains("port: i32"),
        "the ctor popup must show real parameter names + types: {label:?}"
    );
    // The `@param host` body ("hostname or IP literal …") rides through to the
    // rendered help — either on the first parameter or the signature doc.
    let rendered = format!("{help:?}");
    assert!(
        rendered.contains("hostname") || rendered.contains("IP"),
        "the ctor popup must carry the @param host description: {rendered:?}"
    );
}

#[test]
fn test_signature_at_stdlib_ctor_advances_to_second_param() {
    // After the first argument and a comma, the popup must highlight the 2nd
    // parameter (`port`).
    let src = "use std::net::Socket;\nfn main() : void { new Socket(\"x\",  }\n";
    let doc = doc_with(src);
    let help = signature_help::signature_at(&doc, pos_after(src, "new Socket(\"x\", "))
        .expect("new Socket(\"x\", must show a constructor signature");
    assert_eq!(
        help.active_parameter,
        Some(1),
        "the popup must advance to the 2nd parameter after the first comma"
    );
}

#[test]
fn test_member_completion_hides_ffi_symbol_shows_real_methods() {
    let src = "use std::net::Socket;\n\
               fn main() : void {\n  \
                 let sock : Socket = new Socket(\"h\", 1);\n  \
                 sock.x\n}\n";
    let doc = doc_with(src);
    let items = completion::items(&doc, pos_after(src, "  sock."), false);
    let labels: Vec<&str> = items.iter().map(|i| i.label.as_str()).collect();
    assert!(
        !labels.iter().any(|l| l.starts_with("__")),
        "no internal/FFI symbol may leak into member completion, got {labels:?}"
    );
    assert!(
        labels.contains(&"connect"),
        "a Socket value should still propose its real methods (connect), got {labels:?}"
    );
}

#[test]
fn test_fresh_local_completed_against_stale_analysis() {
    // Simulate the debounce race: the rope already has a line the (older)
    // analysis doesn't — the cursor on that new line sits past the analysed
    // body end. The just-declared `sock` must still be proposed.
    let analysed = "fn main() : void { let sock = 1; }";
    let live = "fn main() : void { let sock = 1;\n  s\n}";
    let mut doc = Document::new(live, 1); // rope = live (ahead)
    doc.report = Some(analyze_once(analysed, PATH)); // analysis = older, shorter

    let items = completion::items(&doc, Position::new(1, 3), false); // the `s` on line 1
    let labels: Vec<&str> = items.iter().map(|i| i.label.as_str()).collect();
    assert!(
        labels.contains(&"sock"),
        "a freshly-declared local must be proposed even against a stale analysis, got {labels:?}"
    );
}
