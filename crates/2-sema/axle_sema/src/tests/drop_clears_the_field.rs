//! A release written against any name of a field's storage empties that field.
//!
//! The container's teardown releases the field too, and a destructor is written
//! once per class, so the only place the fact "this instance's field was
//! released by hand" can live is the slot itself. The end-to-end sample cannot
//! tell the two directions apart (the object it builds never runs a
//! destructor), so the clear store is counted on the HIR the real front end
//! produced.

use axle_hir::{HirExprKind, HirLValue, HirProgram, HirStmtKind};

use super::{analyze_code, count_stmts};

/// How many stores of `null` into a field the named function's body carries.
fn field_clears(program: &HirProgram, function: &str) -> usize {
    count_stmts(program, function, |kind| {
        let HirStmtKind::Expression(expr) = kind else {
            return false;
        };
        let HirExprKind::Assign(assign) = &expr.kind else {
            return false;
        };
        matches!(assign.target, HirLValue::Field { .. })
            && matches!(assign.value.kind, HirExprKind::NullLiteral)
    })
}

const HOLDS: &str = "class Holds {
        pub buf : i32[];
        constructor() { self.buf = malloc<i32>(4); }
    }\n";

fn clears_through(release_of: &str) -> usize {
    let source = format!(
        "{HOLDS}fn go() : void {{
            let mut h : Holds = new Holds();
            let mut a : i32[] = h.buf;
            let mut b : i32[] = a;
            {release_of}
        }}"
    );
    let program = analyze_code(&source).expect("the fixture compiles");
    field_clears(&program, "go")
}

#[test]
fn test_drop_through_the_direct_reader_clears_the_field() {
    assert_eq!(clears_through("drop a;"), 1);
}

#[test]
fn test_drop_through_an_alias_of_the_reader_clears_the_field() {
    assert_eq!(
        clears_through("drop b;"),
        1,
        "a second name for the same buffer must find the same container place"
    );
}
