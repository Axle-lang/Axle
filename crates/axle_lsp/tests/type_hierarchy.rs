//! Type hierarchy: prepare resolves a type, subtypes lists implementors,
//! supertypes lists the base / interfaces.

use axle_lsp::analysis::analyze_once;
use axle_lsp::document::Document;
use axle_lsp::type_hierarchy;
use tower_lsp::lsp_types::{Position, Url};

fn doc_with(source: &str) -> Document {
    let mut d = Document::new(source, 1);
    d.report = Some(analyze_once(source, "/tmp/scratch.axle"));
    d
}

fn uri() -> Url {
    Url::parse("file:///tmp/scratch.axle").unwrap()
}

const SRC: &str = "class Animal { name : i32 }\nclass Dog extends Animal { age : i32 }\nfn main() : i32 { return 0; }\n";

#[test]
fn test_subtypes_lists_derived_class() {
    let doc = doc_with(SRC);
    // Cursor on `Animal` in its declaration.
    let col = SRC.lines().next().unwrap().find("Animal").unwrap() as u32;
    let roots = type_hierarchy::prepare(&doc, &uri(), Position::new(0, col)).expect("prepare");
    assert_eq!(roots.len(), 1, "one root for Animal");
    assert_eq!(roots[0].name, "Animal");

    let subs = type_hierarchy::subtypes(&doc, &roots[0]);
    assert!(
        subs.iter().any(|i| i.name == "Dog"),
        "Dog should be a subtype of Animal: {:?}",
        subs.iter().map(|i| &i.name).collect::<Vec<_>>()
    );
}

#[test]
fn test_supertypes_lists_base_class() {
    let doc = doc_with(SRC);
    // Cursor on `Dog` in its declaration.
    let line = 1u32;
    let col = SRC.lines().nth(1).unwrap().find("Dog").unwrap() as u32;
    let roots = type_hierarchy::prepare(&doc, &uri(), Position::new(line, col)).expect("prepare");
    assert_eq!(roots[0].name, "Dog");

    let supers = type_hierarchy::supertypes(&doc, &roots[0]);
    assert!(
        supers.iter().any(|i| i.name == "Animal"),
        "Animal should be a supertype of Dog: {:?}",
        supers.iter().map(|i| &i.name).collect::<Vec<_>>()
    );
}
