//! `textDocument/documentSymbol` — exact name/kind/range/detail mapping.
//!
//! Locks the outline's per-declaration-kind shape: a field/enum-variant's
//! range is its own name token (stamped by the parser before any modifier
//! is consumed — see `parse_struct_field` / `parse_enum_variant`), a
//! class/struct/enum/trait's range is its leading keyword token, and a
//! type alias contributes no outline entry at all (transparent, matches
//! `workspace/symbol`).

use tower_lsp::lsp_types::{DocumentSymbol, Position, Range, SymbolKind};

use axle_lsp::analysis::analyze_once;
use axle_lsp::document::Document;
use axle_lsp::document_symbols::symbols;

const PATH: &str = "/tmp/scratch.axle";

fn doc_with(src: &str) -> Document {
    let mut d = Document::new(src, 1);
    d.report = Some(analyze_once(src, PATH));
    d
}

fn range(l0: u32, c0: u32, l1: u32, c1: u32) -> Range {
    Range::new(Position::new(l0, c0), Position::new(l1, c1))
}

fn child<'a>(sym: &'a DocumentSymbol, name: &str) -> &'a DocumentSymbol {
    sym.children
        .as_ref()
        .expect("symbol carries children")
        .iter()
        .find(|c| c.name == name)
        .unwrap_or_else(|| panic!("missing child `{name}` in {:?}", sym.children))
}

#[test]
fn test_symbols_top_level_function_exact_range() {
    // A function's stamped span is its own `fn` keyword token — the same
    // "leading keyword token" shape as a class/struct/enum/trait head
    // (`type_def_span`), not the whole `fn …{ … }` declaration.
    let src = "fn add(a : i32, b : i32) : i32 { return a + b; }";
    let doc = doc_with(src);
    let syms = symbols(&doc);
    assert_eq!(
        syms.len(),
        1,
        "expected exactly one top-level symbol: {syms:?}"
    );
    let f = &syms[0];
    assert_eq!(f.name, "add");
    assert_eq!(f.kind, SymbolKind::FUNCTION);
    assert_eq!(f.detail.as_deref(), Some("fn add(a: i32, b: i32) : i32"));
    assert_eq!(f.range, range(0, 0, 0, 2), "the `fn` keyword token");
    assert_eq!(f.range, f.selection_range);
    assert!(f.children.is_none(), "a plain function has no children");
}

#[test]
fn test_symbols_class_fields_and_method_exact() {
    let src = "class Point {\n  x : i32,\n  y : i32,\n  fn norm(self) : i32 { return 0; }\n}\n";
    let doc = doc_with(src);
    let syms = symbols(&doc);
    assert_eq!(syms.len(), 1, "no top-level function leaks: {syms:?}");
    let point = &syms[0];
    assert_eq!(point.name, "Point");
    assert_eq!(point.kind, SymbolKind::CLASS);
    // The class's own range is its `class` keyword token, not the whole body.
    assert_eq!(point.range, range(0, 0, 0, 5));

    let children = point.children.as_ref().expect("Point has children");
    assert_eq!(
        children.len(),
        3,
        "expected 2 fields + 1 method: {children:?}"
    );
    // Fields precede methods, in declaration order (mirrors `type_symbol`).
    assert_eq!(children[0].name, "x");
    assert_eq!(children[0].kind, SymbolKind::FIELD);
    assert_eq!(children[0].range, range(1, 2, 1, 3));
    assert_eq!(children[1].name, "y");
    assert_eq!(children[1].kind, SymbolKind::FIELD);
    assert_eq!(children[1].range, range(2, 2, 2, 3));

    let norm = &children[2];
    assert_eq!(norm.kind, SymbolKind::METHOD);
    assert_eq!(
        norm.detail.as_deref(),
        Some("fn Point.norm() : i32"),
        "a method's outline detail carries its fully-qualified HIR name"
    );
}

#[test]
fn test_symbols_struct_fields_exact() {
    let src = "struct Vec2 {\n  x : i32,\n  y : i32,\n}\n";
    let doc = doc_with(src);
    let syms = symbols(&doc);
    assert_eq!(syms.len(), 1);
    let s = &syms[0];
    assert_eq!(s.name, "Vec2");
    assert_eq!(s.kind, SymbolKind::STRUCT);
    assert_eq!(s.range, range(0, 0, 0, 6), "the `struct` keyword token");
    let x = child(s, "x");
    assert_eq!(x.kind, SymbolKind::FIELD);
    assert_eq!(x.range, range(1, 2, 1, 3));
    let y = child(s, "y");
    assert_eq!(y.range, range(2, 2, 2, 3));
}

#[test]
fn test_symbols_enum_variants_exact() {
    let src = "enum Color {\n  Red,\n  Green = 5,\n  Blue,\n}\n";
    let doc = doc_with(src);
    let syms = symbols(&doc);
    assert_eq!(syms.len(), 1);
    let e = &syms[0];
    assert_eq!(e.name, "Color");
    assert_eq!(e.kind, SymbolKind::ENUM);
    assert_eq!(e.range, range(0, 0, 0, 4), "the `enum` keyword token");

    let children = e.children.as_ref().expect("Color has variants");
    assert_eq!(children.len(), 3);
    for c in children {
        assert_eq!(c.kind, SymbolKind::ENUM_MEMBER);
    }
    // Each variant's range is its own name token — width == name length.
    assert_eq!(children[0].name, "Red");
    assert_eq!(children[0].range, range(1, 2, 1, 5));
    assert_eq!(children[1].name, "Green");
    assert_eq!(children[1].range, range(2, 2, 2, 7));
    assert_eq!(children[2].name, "Blue");
    assert_eq!(children[2].range, range(3, 2, 3, 6));
}

#[test]
fn test_symbols_trait_method_exact() {
    let src = "trait Shape {\n  fn area(self) : i32;\n}\n";
    let doc = doc_with(src);
    let syms = symbols(&doc);
    assert_eq!(syms.len(), 1);
    let t = &syms[0];
    assert_eq!(t.name, "Shape");
    assert_eq!(t.kind, SymbolKind::INTERFACE);
    assert_eq!(t.range, range(0, 0, 0, 5), "the `trait` keyword token");

    let children = t.children.as_ref().expect("Shape has a method");
    assert_eq!(children.len(), 1);
    let area = &children[0];
    assert_eq!(area.name, "area");
    assert_eq!(area.kind, SymbolKind::METHOD);
    // A trait method's stamped span is its own `fn` keyword token, not the
    // whole signature or the method name.
    assert_eq!(area.range, range(1, 2, 1, 4));
}

#[test]
fn test_symbols_type_alias_produces_no_symbol() {
    // A type alias is a transparent name shortcut — no outline entry at all,
    // matching `workspace/symbol`'s treatment.
    let src = "type Meters = i32;\n";
    let doc = doc_with(src);
    let syms = symbols(&doc);
    assert!(
        syms.is_empty(),
        "a bare type alias must not surface in the outline: {syms:?}"
    );
}

#[test]
fn test_symbols_class_method_not_duplicated_as_top_level_function() {
    // A class's method must appear only once, nested under its class — not
    // a second time as a bogus top-level FUNCTION entry.
    let src =
        "class Point {\n  fn norm(self) : i32 { return 0; }\n}\nfn main() : i32 { return 0; }\n";
    let doc = doc_with(src);
    let syms = symbols(&doc);
    assert_eq!(
        syms.len(),
        2,
        "expected exactly Point (class) + main (function): {syms:?}"
    );
    let top_level_names: Vec<&str> = syms.iter().map(|s| s.name.as_str()).collect();
    assert!(top_level_names.contains(&"Point"));
    assert!(top_level_names.contains(&"main"));
    // No entry named after the method's bare or qualified spelling at the
    // top level — it must exist only as Point's child.
    assert!(
        !top_level_names.iter().any(|n| n.contains("norm")),
        "the method must not leak into the top-level list: {top_level_names:?}"
    );
    let point = syms.iter().find(|s| s.name == "Point").unwrap();
    assert_eq!(
        point.children.as_ref().map(Vec::len),
        Some(1),
        "the method must be nested exactly once under Point"
    );
}

const GENERIC_BOX: &str = "class Box<T> {
    pub v : T;
    constructor(v : T) { self.v = v; }
    pub fn get(self) : T { return self.v; }
}
fn main() : i32 {
    let a : Box<i32> = new Box<i32>(7);
    let b : Box<i64> = new Box<i64>(8);
    return a.get() + 0;
}
";

/// The outline lists a generic class once, however many instances the program
/// holds: the instances share the declaration's span.
#[test]
fn test_symbols_generic_class_instances_appear_once() {
    let syms = symbols(&doc_with(GENERIC_BOX));
    let names: Vec<_> = syms.iter().map(|s| s.name.as_str()).collect();
    let boxes = names.iter().filter(|n| n.starts_with("Box")).count();
    assert_eq!(boxes, 1, "outline: {names:?}");
}
