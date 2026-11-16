//! Where a block's tail value runs relative to the releases its frame owes,
//! read off a program the real front end produced.
//!
//! A tail runs after the block's statements, so a release appended to them
//! frees what the tail reads before it reads it. A raw address taken from a
//! buffer is invisible to any per-binding test: only the order shows it.

use axle_hir::{HirFunction, HirProgram, HirStmtKind};

use super::analyze_code;

const RAW_ADDRESS_TAIL: &str = "fn address(buf : i8[]) : ptr {\n\
         unsafe { return (buf as ptr<i8>) as i64 as ptr; }\n\
     }\n\
     fn sink(at : ptr, n : i32) : void {\n\
         println(\"${n}\");\n\
     }\n\
     fn send(n : i64) : void {\n\
         let mut buf : i8[] = new i8[n];\n\
         let mut at : ptr = address(buf);\n\
         sink(at, n as i32);\n\
     }\n";

fn function<'p>(program: &'p HirProgram, name: &str) -> &'p HirFunction {
    program
        .functions
        .iter()
        .find(|f| f.name == name)
        .expect("the fixture declares the function")
}

/// **A `Unit` tail runs before the buffer it reaches through a raw address is
/// freed.**
#[test]
fn test_drop_insertion_unit_tail_runs_before_the_frame_releases() {
    let program = analyze_code(RAW_ADDRESS_TAIL).expect("the fixture compiles");
    let body = &function(&program, "send").body;
    assert!(
        body.result.is_none(),
        "the tail call is demoted to a statement ahead of the release"
    );
    let kinds: Vec<&HirStmtKind> = body.stmts.iter().map(|s| &s.kind).collect();
    let call = kinds
        .iter()
        .position(|k| matches!(k, HirStmtKind::Expression(_)))
        .expect("the call to `sink` is a statement");
    let free = kinds
        .iter()
        .position(|k| {
            matches!(
                k,
                HirStmtKind::FreeArray { .. } | HirStmtKind::DropArray { .. }
            )
        })
        .expect("`buf` is released at the block's exit");
    assert!(call < free, "`sink` reads `at` before `buf` is freed");
}

/// The control: a `Unit` tail in a block that owes nothing stays where it is,
/// so the hoist is not a rewrite of every tail. A block in statement position
/// yields no value, so its last expression is lowered as the last statement and
/// no tail result is left for a release to run ahead of. Asked of a nested
/// block: a `void` body has no tail at all (see the test below).
#[test]
fn test_drop_insertion_unit_tail_with_nothing_owed_stays_in_place() {
    let program = analyze_code(
        "fn sink(n : i32) : void {\n\
             println(\"${n}\");\n\
         }\n\
         fn send(n : i32) : void {\n\
             if (n > 0) {\n\
                 sink(n);\n\
             }\n\
         }\n",
    )
    .expect("the fixture compiles");
    let body = &function(&program, "send").body;
    let then_block = body
        .stmts
        .iter()
        .find_map(|stmt| match &stmt.kind {
            HirStmtKind::If(branch) => Some(&branch.then_block),
            _ => None,
        })
        .expect("`send` holds its `if`");
    assert!(
        then_block.result.is_none(),
        "a statement-position block carries no result"
    );
    assert!(
        matches!(
            then_block.stmts.last().map(|stmt| &stmt.kind),
            Some(HirStmtKind::Expression(_))
        ),
        "the call stays the last statement of the block: {:?}",
        then_block.stmts
    );
}

/// A `void` body yields nothing: its last statement is lowered as a statement,
/// so no exit reads it as the value to keep alive.
#[test]
fn test_lowering_void_body_last_statement_is_not_the_body_value() {
    let program = analyze_code(
        "fn sink(n : i32) : void {\n\
             println(\"${n}\");\n\
         }\n\
         fn send(n : i32) : void {\n\
             sink(n);\n\
         }\n",
    )
    .expect("the fixture compiles");
    let body = &function(&program, "send").body;
    assert!(body.result.is_none(), "a `void` body has no value");
    assert!(
        body.stmts
            .iter()
            .any(|stmt| matches!(stmt.kind, HirStmtKind::Expression(_))),
        "the call stays in the body as a statement"
    );
}
