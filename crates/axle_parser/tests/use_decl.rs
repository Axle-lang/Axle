//! Integration tests for the Rust-style `use` directive parsing.
//!
//! Matches the grammar described in
//! `.claude/audit/AXLE_IMPORTS_MIGRATION_ROADMAP.md` §4. The legacy
//! `import { … } from "…";` shape still parses — both coexist during
//! the migration.

use axle_lexer::tokenize;
use axle_parser::parse;
use axle_ast::declaration::{DeclarationKind, UseItem, UseTree};

fn parse_use(code: &str) -> axle_ast::program::Program {
    let tokens = tokenize(code).expect("tokenize");
    parse(tokens).expect("parse")
}

fn first_use(program: &axle_ast::program::Program) -> &axle_ast::declaration::UseDecl {
    match &program.declarations[0].kind {
        DeclarationKind::Use(u) => u,
        other => panic!("expected Use, got {:?}", other),
    }
}

#[test]
fn simple_single_path_leaf() {
    // `use std::io::println;` → Path=[std, io], Tree=Leaf{println}.
    let p = parse_use("use std::io::println;");
    let u = first_use(&p);
    assert_eq!(u.path.len(), 2);
    assert_eq!(u.path[0].name, "std");
    assert_eq!(u.path[1].name, "io");
    match &u.tree {
        UseTree::Leaf { name, alias, .. } => {
            assert_eq!(name, "println");
            assert!(alias.is_none());
        }
        other => panic!("expected Leaf, got {:?}", other),
    }
}

#[test]
fn leaf_with_alias() {
    let p = parse_use("use std::io::println as log;");
    let u = first_use(&p);
    match &u.tree {
        UseTree::Leaf { name, alias, .. } => {
            assert_eq!(name, "println");
            assert_eq!(alias.as_deref(), Some("log"));
        }
        other => panic!("expected Leaf, got {:?}", other),
    }
}

#[test]
fn group_of_leaves() {
    let p = parse_use("use std::io::{println, exit};");
    let u = first_use(&p);
    assert_eq!(u.path.len(), 2);
    match &u.tree {
        UseTree::Group(items) => {
            assert_eq!(items.len(), 2);
            assert!(matches!(
                &items[0],
                UseItem::Leaf { name, alias: None, .. } if name == "println"
            ));
            assert!(matches!(
                &items[1],
                UseItem::Leaf { name, alias: None, .. } if name == "exit"
            ));
        }
        other => panic!("expected Group, got {:?}", other),
    }
}

#[test]
fn group_with_aliases() {
    let p = parse_use("use std::io::{println, eprintln as err};");
    let u = first_use(&p);
    if let UseTree::Group(items) = &u.tree {
        assert_eq!(items.len(), 2);
        match &items[1] {
            UseItem::Leaf { name, alias, .. } => {
                assert_eq!(name, "eprintln");
                assert_eq!(alias.as_deref(), Some("err"));
            }
            other => panic!("expected Leaf at index 1, got {:?}", other),
        }
    } else {
        panic!("expected Group");
    }
}

#[test]
fn nested_group() {
    // `use std::{io::println, system::sleep};`
    let p = parse_use("use std::{io::println, system::sleep};");
    let u = first_use(&p);
    assert_eq!(u.path.len(), 1);
    assert_eq!(u.path[0].name, "std");
    let items = match &u.tree {
        UseTree::Group(items) => items,
        other => panic!("expected Group, got {:?}", other),
    };
    assert_eq!(items.len(), 2);
    match &items[0] {
        UseItem::Nested { segment, tree } => {
            assert_eq!(segment.name, "io");
            assert!(matches!(tree, UseTree::Leaf { name, .. } if name == "println"));
        }
        other => panic!("expected Nested at 0, got {:?}", other),
    }
    match &items[1] {
        UseItem::Nested { segment, tree } => {
            assert_eq!(segment.name, "system");
            assert!(matches!(tree, UseTree::Leaf { name, .. } if name == "sleep"));
        }
        other => panic!("expected Nested at 1, got {:?}", other),
    }
}

#[test]
fn trailing_comma_ok() {
    let p = parse_use("use std::io::{println, exit,};");
    let u = first_use(&p);
    if let UseTree::Group(items) = &u.tree {
        assert_eq!(items.len(), 2);
    } else {
        panic!("expected Group");
    }
}

#[test]
fn module_only_is_leaf_at_parse_time() {
    // Sema will disambiguate module vs symbol; parser consistently
    // emits Leaf { alias: None }.
    let p = parse_use("use std::io;");
    let u = first_use(&p);
    assert_eq!(u.path.len(), 1);
    assert_eq!(u.path[0].name, "std");
    match &u.tree {
        UseTree::Leaf { name, alias, .. } => {
            assert_eq!(name, "io");
            assert!(alias.is_none());
        }
        other => panic!("expected Leaf, got {:?}", other),
    }
}

#[test]
fn empty_group_is_parse_error() {
    let tokens = tokenize("use std::io::{};").expect("tokenize");
    assert!(parse(tokens).is_err(), "empty group must fail to parse");
}

#[test]
fn trailing_colon_colon_is_parse_error() {
    let tokens = tokenize("use std::io::;").expect("tokenize");
    assert!(parse(tokens).is_err(), "trailing `::` must fail to parse");
}

#[test]
fn dot_separator_is_parse_error() {
    // Legacy import uses `/` inside a string, but `.` between segments
    // is neither accepted by the old grammar nor the new one.
    let tokens = tokenize("use std.io::println;").expect("tokenize");
    assert!(parse(tokens).is_err(), "`.` between segments must fail");
}

#[test]
fn import_and_use_coexist() {
    // Both directives should parse in the same file during the
    // migration window — neither is retired yet.
    let code = r#"
        import { println } from "std/io";
        use std::system::exit;
    "#;
    let tokens = tokenize(code).expect("tokenize");
    let program = parse(tokens).expect("parse");
    assert_eq!(program.declarations.len(), 2);
    assert!(matches!(
        program.declarations[0].kind,
        DeclarationKind::Import(_)
    ));
    assert!(matches!(program.declarations[1].kind, DeclarationKind::Use(_)));
}
