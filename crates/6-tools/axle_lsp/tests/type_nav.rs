//! `typeDefinition` + `implementation` handler tests.

use tower_lsp::lsp_types::{Position, Url};

use axle_lsp::analysis::analyze_once;
use axle_lsp::document::Document;
use axle_lsp::type_nav;

fn doc_with(source: &str) -> Document {
    let mut d = Document::new(source, 1);
    d.report = Some(analyze_once(source, "/tmp/scratch.axle"));
    d
}

fn uri() -> Url {
    "file:///tmp/scratch.axle".parse().unwrap()
}

/// Column of the first occurrence of `needle` on `line` (0-based).
fn col_of(src: &str, line: u32, needle: &str) -> u32 {
    src.lines()
        .nth(line as usize)
        .unwrap()
        .find(needle)
        .unwrap() as u32
}

#[test]
fn type_definition_jumps_to_value_class() {
    let src = "\
class Point { x : i32, fn get(self) : i32 { return self.x; } }
fn main() : void { var p = new Point(); p.get(); }
";
    let doc = doc_with(src);
    // Cursor on the receiver `p` of `p.get()` — its type is `Point`.
    let line = 1u32;
    let col = col_of(src, line, "p.get");
    let loc = type_definition_at_first(&doc, line, col);
    assert!(
        loc.is_some(),
        "typeDefinition should resolve the value's class"
    );
}

#[test]
fn implementation_finds_subtype() {
    let src = "\
class Greeter { fn handle(self) : i32 { return 7; } }
class Bot extends Greeter { value : i32, constructor(v : i32) { self.value = v; } }
fn use_g(g : Greeter) : void { g.handle(); }
";
    let doc = doc_with(src);
    assert!(
        doc.report
            .as_ref()
            .and_then(|r| r.analysis.as_ref())
            .is_some(),
        "test program must compile for implementation lookup"
    );
    // Cursor on the receiver `g` (typed `Greeter`) of `g.handle()`.
    let line = 2u32;
    let col = col_of(src, line, "g.handle");
    let impls = type_nav::implementation_at(&doc, &uri(), Position::new(line, col))
        .expect("implementation resolves");
    assert!(
        !impls.is_empty(),
        "expected `Bot` (extends Greeter) among implementors, got none"
    );
}

fn type_definition_at_first(
    doc: &Document,
    line: u32,
    col: u32,
) -> Option<tower_lsp::lsp_types::Location> {
    type_nav::type_definition_at(doc, &uri(), Position::new(line, col))
}
