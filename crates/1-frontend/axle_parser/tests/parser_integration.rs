//! Integration tests for Axle parser.

use axle_ast::ExternLink;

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

/// `extern "<abi>"` qualifies three declarations, and only the keyword after
/// the ABI string says which. The dispatch routes a bare marker to the function
/// parser, so the two type forms are routed by lookahead — and the test that
/// matters is that adding them did not steal `extern "C" fn`, which the whole
/// stdlib uses.
#[test]
fn test_parse_extern_qualifies_fn_struct_and_class() {
    use axle_ast::{DeclarationKind, ExternAbi};

    let src = "extern \"C\" fn sleepMillis(ms : i64) : void;\n\
               extern \"C\" struct Rect { pub x : i32; pub y : i32; }\n\
               extern \"C\" class Handle { pub id : i64; }\n\
               struct Plain { pub x : i32; }\n\
               class Ordinary { pub id : i64; }\n";
    let tokens = axle_lexer::tokenize(src).expect("the source lexes");
    let program = parse(tokens).expect("the source parses");

    let kinds: Vec<&DeclarationKind> = program.declarations.iter().map(|d| &d.kind).collect();
    assert_eq!(kinds.len(), 5, "one declaration each: {kinds:?}");

    match kinds[0] {
        DeclarationKind::Function(f) => assert_eq!(
            f.extern_link,
            Some(ExternLink::Import(ExternAbi::C)),
            "a body-less `extern \"C\" fn` still reaches the fn parser, as an import"
        ),
        other => panic!("expected a function, got {other:?}"),
    }
    match kinds[1] {
        DeclarationKind::Struct(s) => {
            assert_eq!(
                s.extern_abi,
                Some(ExternAbi::C),
                "`extern \"C\" struct` is marked"
            )
        }
        other => panic!("expected a struct, got {other:?}"),
    }
    match kinds[2] {
        DeclarationKind::Class(c) => {
            assert_eq!(
                c.extern_abi,
                Some(ExternAbi::C),
                "`extern \"C\" class` is marked"
            )
        }
        other => panic!("expected a class, got {other:?}"),
    }
    match kinds[3] {
        DeclarationKind::Struct(s) => {
            assert!(s.extern_abi.is_none(), "a plain struct is not marked")
        }
        other => panic!("expected a struct, got {other:?}"),
    }
    match kinds[4] {
        DeclarationKind::Class(c) => assert!(c.extern_abi.is_none(), "a plain class is not marked"),
        other => panic!("expected a class, got {other:?}"),
    }
}

/// An `extern "<abi>" from "<lib>" { … }` block expands to the same
/// declarations the long form produces, and records the library.
///
/// The library half is what the block adds, and the only place it can be
/// checked without a linker: it reaches `axle build` as `Program::link_libs`
/// and is spent on the link line there. A corpus sample cannot cover it,
/// because no spelling of the C runtime resolves on all three platforms.
#[test]
fn test_parse_extern_block_records_its_library() {
    use axle_ast::{DeclarationKind, ExternAbi, ExternLink};

    let src = "extern \"C\" from \"user32\" {\n\
               fn RegisterClassExW(wc : ptr) : i32;\n\
               fn CreateWindowExW(style : i32) : ptr;\n\
               }\n";
    let tokens = axle_lexer::tokenize(src).expect("the source lexes");
    let program = parse(tokens).expect("the source parses");

    assert_eq!(
        program.link_libs,
        vec!["user32".to_string()],
        "the block names where its symbols come from"
    );
    assert_eq!(program.declarations.len(), 2, "one declaration per member");
    for d in &program.declarations {
        match &d.kind {
            DeclarationKind::Function(f) => assert_eq!(
                f.extern_link,
                Some(ExternLink::Import(ExternAbi::C)),
                "each member is an import under the block ABI"
            ),
            other => panic!("expected a function, got {other:?}"),
        }
    }
}

/// The ABI string is part of the marker, so a bare `extern` is a parse error
/// rather than a silent default to C — the guess it would make is the one a
/// call across the boundary cannot survive getting wrong.
#[test]
fn test_parse_extern_without_abi_string_is_rejected() {
    let tokens = axle_lexer::tokenize(
        "extern fn f() : void;
",
    )
    .expect("the source lexes");
    assert!(
        parse(tokens).is_err(),
        "`extern` with no ABI string must not parse"
    );
}

/// An ABI nobody implements is refused at the declaration, where the spelling
/// is visible, instead of lowering to the platform default and calling with the
/// wrong convention.
#[test]
fn test_parse_extern_unknown_abi_is_rejected() {
    let tokens = axle_lexer::tokenize(
        "extern \"stdcall\" fn f() : void;
",
    )
    .expect("the source lexes");
    assert!(
        parse(tokens).is_err(),
        "an unimplemented ABI must not parse"
    );
}
