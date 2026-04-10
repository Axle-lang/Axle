//! Recursive descent parser for Axle language.
//!
//! Combines recursive descent for declarations/statements with
//! Pratt parsing (top-down operator precedence) for expressions.

pub(crate) mod declarations;
pub(crate) mod error;
pub(crate) mod expressions;
pub(crate) mod messages;
pub(crate) mod operator;
pub(crate) mod parser;
pub(crate) mod statements;
pub(crate) mod types;

pub use error::ParseError;
pub use parser::Parser;

use axle_ast::{Program, SpannedToken};

/// Main parsing entry point
/// Input: tokens from lexer
/// Output: Program or list of parse errors
pub fn parse(tokens: Vec<SpannedToken>) -> Result<Program, Vec<ParseError>> {
    let mut parser = Parser::new(tokens);
    match parser.parse_program() {
        Ok(program) => {
            let errors = parser.take_errors();
            if errors.is_empty() {
                Ok(program)
            } else {
                Err(errors)
            }
        }
        Err(e) => {
            let mut errors = parser.take_errors();
            errors.push(e);
            Err(errors)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_ast::tokenize;
    use axle_ast::DeclarationKind;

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

    // ============ IMPORT TESTS ============

    #[test]
    fn test_parse_simple_import() {
        let code = r#"import { sqrt } from "std/math";"#;
        let tokens = tokenize(code).expect("Tokenize failed");
        let result = parse(tokens);
        assert!(result.is_ok(), "Failed to parse simple import");

        let program = result.unwrap();
        assert_eq!(
            program.declarations.len(),
            1,
            "Expected exactly 1 declaration"
        );

        match &program.declarations[0].kind {
            DeclarationKind::Import(import) => {
                assert_eq!(import.source, "std/math", "Wrong import source");
                assert_eq!(import.items.len(), 1, "Expected exactly 1 import item");

                let item = &import.items[0];
                assert_eq!(item.name, "sqrt", "Wrong item name");
                assert_eq!(item.alias, None, "Expected no alias");
                assert!(
                    !item.span.is_synthetic(),
                    "ImportItem span must be recorded"
                );
            }
            other => panic!("Expected DeclarationKind::Import, got {other:?}"),
        }
    }

    #[test]
    fn test_parse_import_with_alias() {
        let code = r#"import { ArrayList as List } from "std/collections";"#;
        let tokens = tokenize(code).expect("Tokenize failed");
        let result = parse(tokens);
        assert!(result.is_ok(), "Failed to parse aliased import");

        let program = result.unwrap();
        assert_eq!(
            program.declarations.len(),
            1,
            "Expected exactly 1 declaration"
        );

        match &program.declarations[0].kind {
            DeclarationKind::Import(import) => {
                assert_eq!(import.source, "std/collections", "Wrong import source");
                assert_eq!(import.items.len(), 1, "Expected exactly 1 import item");

                let item = &import.items[0];
                assert_eq!(item.name, "ArrayList", "Wrong item name");
                assert_eq!(item.alias, Some("List".to_string()), "Wrong alias");
                assert!(
                    !item.span.is_synthetic(),
                    "ImportItem span must be recorded"
                );
            }
            other => panic!("Expected DeclarationKind::Import, got {other:?}"),
        }
    }

    #[test]
    fn test_parse_import_multiple_items() {
        let code = r#"import { sqrt, pow as power, abs } from "std/math";"#;
        let tokens = tokenize(code).expect("Tokenize failed");
        let result = parse(tokens);
        assert!(result.is_ok(), "Failed to parse multi-item import");

        let program = result.unwrap();
        assert_eq!(
            program.declarations.len(),
            1,
            "Expected exactly 1 declaration"
        );

        match &program.declarations[0].kind {
            DeclarationKind::Import(import) => {
                assert_eq!(import.source, "std/math", "Wrong import source");
                assert_eq!(import.items.len(), 3, "Expected exactly 3 import items");

                // Item 1: sqrt
                assert_eq!(import.items[0].name, "sqrt", "Item 0: wrong name");
                assert_eq!(import.items[0].alias, None, "Item 0: expected no alias");
                assert!(
                    !import.items[0].span.is_synthetic(),
                    "Item 0: span not recorded"
                );

                // Item 2: pow as power
                assert_eq!(import.items[1].name, "pow", "Item 1: wrong name");
                assert_eq!(
                    import.items[1].alias,
                    Some("power".to_string()),
                    "Item 1: wrong alias"
                );
                assert!(
                    !import.items[1].span.is_synthetic(),
                    "Item 1: span not recorded"
                );

                // Item 3: abs
                assert_eq!(import.items[2].name, "abs", "Item 2: wrong name");
                assert_eq!(import.items[2].alias, None, "Item 2: expected no alias");
                assert!(
                    !import.items[2].span.is_synthetic(),
                    "Item 2: span not recorded"
                );
            }
            other => panic!("Expected DeclarationKind::Import, got {other:?}"),
        }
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
    fn test_parse_multiple_imports_and_exports() {
        let code = r#"
import { sqrt, pow } from "std/math";
import { Thread, Channel as Chan } from "std/thread";
export { sqrt, pow, Thread };
"#;
        let tokens = tokenize(code).expect("Tokenize failed");
        let result = parse(tokens);
        assert!(result.is_ok(), "Failed to parse multiple imports/exports");

        let program = result.unwrap();
        assert_eq!(
            program.declarations.len(),
            3,
            "Expected exactly 3 declarations (2 imports + 1 export)"
        );

        // Declaration 1: import { sqrt, pow } from "std/math"
        match &program.declarations[0].kind {
            DeclarationKind::Import(import) => {
                assert_eq!(import.source, "std/math", "Decl 0: wrong source");
                assert_eq!(import.items.len(), 2, "Decl 0: expected 2 items");
            }
            other => panic!("Decl 0: expected Import, got {other:?}"),
        }

        // Declaration 2: import { Thread, Channel as Chan } from "std/thread"
        match &program.declarations[1].kind {
            DeclarationKind::Import(import) => {
                assert_eq!(import.source, "std/thread", "Decl 1: wrong source");
                assert_eq!(import.items.len(), 2, "Decl 1: expected 2 items");
                assert_eq!(import.items[0].name, "Thread", "Decl 1, Item 0: wrong name");
                assert_eq!(
                    import.items[1].name, "Channel",
                    "Decl 1, Item 1: wrong name"
                );
                assert_eq!(
                    import.items[1].alias,
                    Some("Chan".to_string()),
                    "Decl 1, Item 1: wrong alias"
                );
            }
            other => panic!("Decl 1: expected Import, got {other:?}"),
        }

        // Declaration 3: export { sqrt, pow, Thread }
        match &program.declarations[2].kind {
            DeclarationKind::ExportList(items) => {
                assert_eq!(items.len(), 3, "Decl 2: expected 3 export items");
                assert_eq!(items[0].name, "sqrt", "Decl 2, Item 0: wrong name");
                assert_eq!(items[1].name, "pow", "Decl 2, Item 1: wrong name");
                assert_eq!(items[2].name, "Thread", "Decl 2, Item 2: wrong name");
            }
            other => panic!("Decl 2: expected ExportList, got {other:?}"),
        }
    }

    #[test]
    fn test_import_item_span_recorded() {
        let code = r#"import { sqrt, pow } from "std/math";"#;
        let tokens = tokenize(code).expect("Tokenize failed");
        let result = parse(tokens);
        assert!(result.is_ok(), "Failed to parse import with span tracking");

        let program = result.unwrap();
        assert_eq!(program.declarations.len(), 1, "Expected 1 declaration");

        match &program.declarations[0].kind {
            DeclarationKind::Import(import) => {
                assert_eq!(import.items.len(), 2, "Expected 2 import items");
                for (idx, item) in import.items.iter().enumerate() {
                    assert!(
                        !item.span.is_synthetic(),
                        "ImportItem[{idx}] ({}) must have recorded span, not synthetic",
                        item.name
                    );
                    assert!(
                        item.span.start < item.span.end,
                        "ImportItem[{idx}] ({}) span must be valid: start={} < end={}",
                        item.name,
                        item.span.start,
                        item.span.end
                    );
                }
            }
            other => panic!("Expected DeclarationKind::Import, got {other:?}"),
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
}
