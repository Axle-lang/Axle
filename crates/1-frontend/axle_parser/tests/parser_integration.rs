//! Integration tests for Axle parser.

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

/// `native` qualifies three declarations, and only the token after it says
/// which. The dispatch used to route every `native` to the function parser, so
/// the two type forms had to be routed by lookahead — and the test that matters
/// is that adding them did not steal `native fn`, which the whole stdlib uses.
#[test]
fn test_parse_native_qualifies_fn_struct_and_class() {
    use axle_ast::DeclarationKind;

    let src = "native fn sleepMillis(ms : i64) : void;\n\
               native struct Rect { pub x : i32; pub y : i32; }\n\
               native class Handle { pub id : i64; }\n\
               struct Plain { pub x : i32; }\n\
               class Ordinary { pub id : i64; }\n";
    let tokens = axle_lexer::tokenize(src).expect("the source lexes");
    let program = parse(tokens).expect("the source parses");

    let kinds: Vec<&DeclarationKind> = program.declarations.iter().map(|d| &d.kind).collect();
    assert_eq!(kinds.len(), 5, "one declaration each: {kinds:?}");

    match kinds[0] {
        DeclarationKind::Function(f) => {
            assert!(f.is_native, "`native fn` still reaches the fn parser")
        }
        other => panic!("expected a function, got {other:?}"),
    }
    match kinds[1] {
        DeclarationKind::Struct(s) => assert!(s.is_native, "`native struct` is marked"),
        other => panic!("expected a struct, got {other:?}"),
    }
    match kinds[2] {
        DeclarationKind::Class(c) => assert!(c.is_native, "`native class` is marked"),
        other => panic!("expected a class, got {other:?}"),
    }
    match kinds[3] {
        DeclarationKind::Struct(s) => assert!(!s.is_native, "a plain struct is not marked"),
        other => panic!("expected a struct, got {other:?}"),
    }
    match kinds[4] {
        DeclarationKind::Class(c) => assert!(!c.is_native, "a plain class is not marked"),
        other => panic!("expected a class, got {other:?}"),
    }
}
