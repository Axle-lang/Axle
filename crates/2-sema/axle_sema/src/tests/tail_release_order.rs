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
         let mut buf : i8[] = malloc<i8>(n);\n\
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

/// The control: a `Unit` tail in a frame that owes nothing stays the block's
/// tail, so the hoist is not a rewrite of every tail.
#[test]
fn test_drop_insertion_unit_tail_with_nothing_owed_stays_in_place() {
    let program = analyze_code(
        "fn sink(n : i32) : void {\n\
             println(\"${n}\");\n\
         }\n\
         fn send(n : i32) : void {\n\
             sink(n);\n\
         }\n",
    )
    .expect("the fixture compiles");
    assert!(function(&program, "send").body.result.is_some());
}
