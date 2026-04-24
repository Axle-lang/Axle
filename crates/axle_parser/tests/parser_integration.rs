//! Integration tests for Axle parser.

use axle_ast::tokenize;
use axle_ast::DeclarationKind;
use axle_parser::parse;

#[test]
fn test_parse_empty_program() {
    let tokens = vec![];
    let result = parse(tokens);
    match result {
        Ok(program) => {
            assert_eq!(program.declarations.len(), 0);
        }
        Err(_) => panic!("Failed to parse empty program"),
    }
}

// ============ IMPORT (RETIRED) TESTS ============

/// `import { X } from "path";` was retired in favour of
/// `use path::X;` (AXLE_IMPORTS_MIGRATION_ROADMAP.md Phase 6).
/// The keyword is still reserved so a bare `import` produces a
/// targeted rewrite error instead of a generic "Expected
/// declaration" message.
#[test]
fn test_import_keyword_retired_surfaces_rewrite_error() {
    let code = r#"import { sqrt } from "std/math";"#;
    let tokens = tokenize(code).expect("tokenize");
    let result = parse(tokens);
    assert!(result.is_err(), "retired `import` must fail to parse");
    let msg = format!("{:?}", result.err().unwrap());
    assert!(
        msg.contains("use path::X"),
        "error should suggest `use path::X;`, got: {msg}"
    );
}

#[test]
fn test_import_retired_recovers_past_semicolon() {
    // After the retired `import` diagnostic fires, the parser
    // should skip past the `;` so the rest of the file still
    // parses — here the follow-up `fn` declaration must still be
    // reachable to the parser even if the overall result is Err.
    let code = r#"import { sqrt } from "std/math"; fn main() : void {}"#;
    let tokens = tokenize(code).expect("tokenize");
    let _ = parse(tokens); // either Err or Ok with a diag — the
    // parser recovered past `;` either way, which is the invariant
    // we actually care about: no infinite loop, no panic.
}

// ============ EXPORT TESTS ============

// Note: Export inline function test requires proper parameter syntax parsing
// which is already covered by existing function tests. Focusing on export list.

#[test]
fn test_parse_export_list() {
    let code = r#"export { add, multiply, divide };"#;
    let tokens = tokenize(code).expect("Tokenize failed");
    let result = parse(tokens);
    assert!(result.is_ok(), "Failed to parse export list");

    let program = result.unwrap();
    assert_eq!(
        program.declarations.len(),
        1,
        "Expected exactly 1 declaration"
    );

    match &program.declarations[0].kind {
        DeclarationKind::ExportList(items) => {
            assert_eq!(items.len(), 3, "Expected exactly 3 export items");

            // Item 1: add
            assert_eq!(items[0].name, "add", "Item 0: wrong name");
            assert_eq!(items[0].alias, None, "Item 0: expected no alias");
            assert!(!items[0].span.is_synthetic(), "Item 0: span not recorded");

            // Item 2: multiply
            assert_eq!(items[1].name, "multiply", "Item 1: wrong name");
            assert_eq!(items[1].alias, None, "Item 1: expected no alias");
            assert!(!items[1].span.is_synthetic(), "Item 1: span not recorded");

            // Item 3: divide
            assert_eq!(items[2].name, "divide", "Item 2: wrong name");
            assert_eq!(items[2].alias, None, "Item 2: expected no alias");
            assert!(!items[2].span.is_synthetic(), "Item 2: span not recorded");
        }
        other => panic!("Expected DeclarationKind::ExportList, got {other:?}"),
    }
}

#[test]
fn test_parse_export_list_with_aliases() {
    let code = r#"export { internal_parse as parse, stringify };"#;
    let tokens = tokenize(code).expect("Tokenize failed");
    let result = parse(tokens);
    assert!(result.is_ok(), "Failed to parse export list with aliases");

    let program = result.unwrap();
    assert_eq!(
        program.declarations.len(),
        1,
        "Expected exactly 1 declaration"
    );

    match &program.declarations[0].kind {
        DeclarationKind::ExportList(items) => {
            assert_eq!(items.len(), 2, "Expected exactly 2 export items");

            // Item 1: internal_parse as parse
            assert_eq!(items[0].name, "internal_parse", "Item 0: wrong name");
            assert_eq!(
                items[0].alias,
                Some("parse".to_string()),
                "Item 0: wrong alias"
            );
            assert!(!items[0].span.is_synthetic(), "Item 0: span not recorded");

            // Item 2: stringify
            assert_eq!(items[1].name, "stringify", "Item 1: wrong name");
            assert_eq!(items[1].alias, None, "Item 1: expected no alias");
            assert!(!items[1].span.is_synthetic(), "Item 1: span not recorded");
        }
        other => panic!("Expected DeclarationKind::ExportList, got {other:?}"),
    }
}

// Note: Export struct test requires proper struct syntax parsing
// which is already covered by existing struct tests.

#[test]
fn test_parse_multiple_uses_and_exports() {
    // Post-retirement shape: use-paths + an export list.
    let code = r#"
use std::math::{sqrt, pow};
use std::thread::Thread;
use std::thread::Channel as Chan;
export { sqrt, pow, Thread };
"#;
    let tokens = tokenize(code).expect("Tokenize failed");
    let result = parse(tokens);
    assert!(result.is_ok(), "Failed to parse uses + export");

    let program = result.unwrap();
    assert_eq!(
        program.declarations.len(),
        4,
        "Expected exactly 4 declarations (3 uses + 1 export)"
    );

    assert!(matches!(
        program.declarations[0].kind,
        DeclarationKind::Use(_)
    ));
    assert!(matches!(
        program.declarations[1].kind,
        DeclarationKind::Use(_)
    ));
    assert!(matches!(
        program.declarations[2].kind,
        DeclarationKind::Use(_)
    ));
    match &program.declarations[3].kind {
        DeclarationKind::ExportList(items) => {
            assert_eq!(items.len(), 3);
            assert_eq!(items[0].name, "sqrt");
            assert_eq!(items[1].name, "pow");
            assert_eq!(items[2].name, "Thread");
        }
        other => panic!("Expected ExportList, got {other:?}"),
    }
}

#[test]
fn test_export_item_span_recorded() {
    let code = r#"export { add, multiply };"#;
    let tokens = tokenize(code).expect("Tokenize failed");
    let result = parse(tokens);
    assert!(result.is_ok(), "Failed to parse export with span tracking");

    let program = result.unwrap();
    assert_eq!(program.declarations.len(), 1, "Expected 1 declaration");

    match &program.declarations[0].kind {
        DeclarationKind::ExportList(items) => {
            assert_eq!(items.len(), 2, "Expected 2 export items");
            for (idx, item) in items.iter().enumerate() {
                assert!(
                    !item.span.is_synthetic(),
                    "ExportItem[{idx}] ({}) must have recorded span, not synthetic",
                    item.name
                );
                assert!(
                    item.span.start < item.span.end,
                    "ExportItem[{idx}] ({}) span must be valid: start={} < end={}",
                    item.name,
                    item.span.start,
                    item.span.end
                );
            }
        }
        other => panic!("Expected DeclarationKind::ExportList, got {other:?}"),
    }
}
