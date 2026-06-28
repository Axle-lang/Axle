//! Regression guard for BUG-2: hovering a stdlib symbol must show the
//! *source* spelling (`fn sin(x: f64) : f64`), never the FFI-mangled
//! symbol (`__axle_stdlib_math_Math_sin`) nor the synthetic `argN`
//! placeholder. The synthesised native `HirFunction` carries the source
//! name in `name` (display) and the mangled symbol in `link_name`, and
//! the metadata now carries the real parameter names.

use axle_lsp::analysis::analyze_once;
use axle_lsp::document::Document;
use axle_lsp::hover;
use tower_lsp::lsp_types::{HoverContents, Position};

fn doc_with(source: &str) -> Document {
    let mut d = Document::new(source, 1);
    d.report = Some(analyze_once(source, "/tmp/scratch.axle"));
    d
}

fn hover_text(doc: &Document, line: u32, col: u32) -> String {
    match hover::hover_at(doc, Position::new(line, col))
        .expect("hover")
        .contents
    {
        HoverContents::Markup(m) => m.value,
        other => panic!("expected markup hover, got {other:?}"),
    }
}

#[test]
fn test_hover_stdlib_static_method_shows_source_name_not_ffi_symbol() {
    let src = "use std::math;\n\nfn main() : void {\n    let y : f64 = Math::sin(1.0);\n}\n";
    let doc = doc_with(src);
    let line = 3u32;
    let col = src.lines().nth(3).unwrap().find("sin").unwrap() as u32;
    let text = hover_text(&doc, line, col);
    assert!(!text.contains("__axle"), "leaked FFI symbol: {text}");
    assert!(
        !text.contains("arg0"),
        "leaked synthetic param name: {text}"
    );
    assert!(text.contains("sin"), "method name missing: {text}");
    assert!(
        text.contains("x: f64") || text.contains("x : f64"),
        "real parameter name missing: {text}"
    );
}
