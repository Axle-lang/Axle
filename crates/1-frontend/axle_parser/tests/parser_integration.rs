//! Integration tests for Axle parser.

use axle_ast::declaration::ExternLink;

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
    use axle_ast::declaration::{DeclarationKind, ExternAbi};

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
/// declarations the long form produces, and records the library on each.
///
/// The library half is what the block adds, and the only place it can be
/// checked without a linker: each member's `extern_from` is what sema turns
/// into the link line. A corpus sample cannot cover it, because no spelling
/// of the C runtime resolves on all three platforms.
#[test]
fn test_parse_extern_block_records_its_library() {
    use axle_ast::declaration::{DeclarationKind, ExternAbi, ExternLink};

    let src = "extern \"C\" from \"user32\" {\n\
               fn RegisterClassExW(wc : ptr) : i32;\n\
               fn CreateWindowExW(style : i32) : ptr;\n\
               }\n";
    let tokens = axle_lexer::tokenize(src).expect("the source lexes");
    let program = parse(tokens).expect("the source parses");

    assert_eq!(program.declarations.len(), 2, "one declaration per member");
    for d in &program.declarations {
        match &d.kind {
            DeclarationKind::Function(f) => {
                assert_eq!(
                    f.extern_link,
                    Some(ExternLink::Import(ExternAbi::C)),
                    "each member is an import under the block ABI"
                );
                assert_eq!(
                    f.extern_from.as_ref().map(|origin| origin.lib.as_str()),
                    Some("user32"),
                    "each member names where its symbol comes from"
                );
            }
            other => panic!("expected a function, got {other:?}"),
        }
    }
}

/// The block's annotations are copied onto each member ahead of the member's
/// own, and the count says where the block's end — the one thing a formatter
/// needs to put them back on the block head.
#[test]
fn test_parse_extern_block_counts_the_annotations_it_wrote() {
    use axle_ast::declaration::DeclarationKind;

    let src = "@target(os = windows) extern \"C\" from \"k\" {\n\
               @target(arch = x86_64) fn a() : i32;\n\
               fn b() : i32;\n\
               }\n";
    let program =
        parse(axle_lexer::tokenize(src).expect("the source lexes")).expect("the source parses");

    let shape: Vec<(usize, usize)> = program
        .declarations
        .iter()
        .map(|d| match &d.kind {
            DeclarationKind::Function(f) => (
                f.extern_from
                    .as_ref()
                    .map_or(usize::MAX, |origin| origin.block_annotation_count),
                f.annotations.len(),
            ),
            other => panic!("expected a function, got {other:?}"),
        })
        .collect();
    assert_eq!(
        shape,
        vec![(1, 2), (1, 1)],
        "one block annotation on each, plus a's own"
    );
}

/// Two blocks written side by side over one library are two blocks: what ties
/// a member to its block is the block's span, which is the same for every member
/// of one block and shared by no other — and it opens at the block's first
/// annotation and closes at the `}`.
#[test]
fn test_parse_extern_block_members_share_one_block_span() {
    use axle_ast::declaration::DeclarationKind;

    let src = "@target(os = windows) extern \"C\" from \"k\" { fn a() : i32; fn b() : i32; }\n\
               extern \"C\" from \"k\" { fn c() : i32; }\n";
    let program =
        parse(axle_lexer::tokenize(src).expect("the source lexes")).expect("the source parses");

    let blocks: Vec<(u32, u32)> = program
        .declarations
        .iter()
        .map(|d| match &d.kind {
            DeclarationKind::Function(f) => {
                let block = f.extern_from.as_ref().expect("a block member").block;
                (block.start(), block.end())
            }
            other => panic!("expected a function, got {other:?}"),
        })
        .collect();
    assert_eq!(blocks[0], blocks[1], "a and b are one block");
    assert_ne!(blocks[1], blocks[2], "c is another block");
    assert_eq!(blocks[0].0, 0, "the block opens at its annotation");
    let first_close = src.find('}').expect("the first block closes") as u32 + 1;
    assert_eq!(blocks[0].1, first_close, "and closes at its `}}`");
}

/// A block with no member expands to no declaration, so it is recorded on the
/// program: a consumer that prints the tree back would otherwise delete it.
#[test]
fn test_parse_empty_extern_block_is_recorded_on_the_program() {
    let src = "@target(os = windows) extern \"C\" from \"k\" {}\nfn main() : i32 { return 0; }\n";
    let program =
        parse(axle_lexer::tokenize(src).expect("the source lexes")).expect("the source parses");

    assert_eq!(
        program.declarations.len(),
        1,
        "an empty block declares nothing"
    );
    assert_eq!(program.empty_extern_blocks.len(), 1);
    let block = &program.empty_extern_blocks[0];
    assert_eq!(block.lib, "k");
    assert_eq!(block.annotations.len(), 1, "its own annotation is kept");
    assert_eq!(block.span.start(), 0);
    assert_eq!(
        block.span.end() as usize,
        src.find("{}").expect("the block body") + "{}".len()
    );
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

/// An unclosed `(` inside a broken statement must not make the `}` that closes
/// its block look nested: the declaration after the block is still read.
#[test]
fn test_recovery_after_an_unclosed_paren_keeps_the_next_declaration() {
    use axle_ast::declaration::DeclarationKind;

    let src = "fn f() : void { let a = (1; let b = 2; }\nfn g() : void { }\n";
    let tokens = axle_lexer::tokenize(src).expect("the source lexes");
    let (program, errors) = axle_parser::parse_recovering(tokens);

    assert!(!errors.is_empty(), "the unclosed paren is reported");
    let reads_g = program.declarations.iter().any(|d| match &d.kind {
        DeclarationKind::Function(f) => f.name == "g",
        _ => false,
    });
    assert!(reads_g, "the declaration after the broken block survives");
}
