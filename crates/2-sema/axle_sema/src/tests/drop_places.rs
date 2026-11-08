//! The places a `drop` leaves empty: a field, an alias of a field, a slot.
//!
//! The ownership lattice keys a place by the spelling it was read through, and a
//! release ends the life of every spelling of the storage. Each refusal below is
//! asserted on its code, and each acceptance beside it is the near miss that
//! must stay legal — a slot refilled, a field refilled, a variable index the
//! lattice cannot name.

use axle_hir::{HirExprKind, HirLValue, HirProgram, HirStmtKind};

use super::{analyze_code, count_stmts};
use crate::error::ErrorCode;

const CELL: &str = "class Cell {
        pub buf : i32[];
        constructor() { self.buf = malloc<i32>(2); }
    }\n";

fn codes(source: &str) -> Vec<ErrorCode> {
    match analyze_code(source) {
        Ok(_) => Vec::new(),
        Err(errors) => errors.iter().map(|e| e.code).collect(),
    }
}

#[test]
fn test_read_of_a_slot_after_its_constant_drop_is_use_after_drop() {
    let found = codes(
        "fn go() : i32 {
            let mut a : i32[][] = malloc<i32[]>(2);
            a[0] = malloc<i32>(2);
            drop a[0];
            return a[0][0];
        }",
    );
    assert!(found.contains(&ErrorCode::E0506), "{found:?}");
}

#[test]
fn test_second_drop_of_the_same_constant_slot_is_use_after_drop() {
    let found = codes(
        "fn go() : void {
            let mut a : i32[][] = malloc<i32[]>(2);
            a[0] = malloc<i32>(2);
            drop a[0];
            drop a[0];
        }",
    );
    assert!(found.contains(&ErrorCode::E0506), "{found:?}");
}

#[test]
fn test_slot_refilled_after_its_drop_may_be_dropped_again() {
    let found = codes(
        "fn go() : void {
            let mut a : i32[][] = malloc<i32[]>(2);
            a[0] = malloc<i32>(2);
            drop a[0];
            a[0] = malloc<i32>(2);
            drop a[0];
        }",
    );
    assert!(found.is_empty(), "{found:?}");
}

#[test]
fn test_variable_index_drops_are_not_refused() {
    let found = codes(
        "fn go(i : i32) : void {
            let mut a : i32[][] = malloc<i32[]>(2);
            a[0] = malloc<i32>(2);
            drop a[i];
            drop a[i];
        }",
    );
    assert!(found.is_empty(), "{found:?}");
}

#[test]
fn test_drop_of_a_slot_of_a_borrowed_array_is_refused() {
    let found = codes("fn go(xs : i32[][]) : void { drop xs[0]; }");
    assert!(found.contains(&ErrorCode::E0514), "{found:?}");
}

#[test]
fn test_read_of_a_field_through_its_container_after_dropping_an_alias_is_refused() {
    let source = format!(
        "{CELL}fn go() : i32 {{
            let mut h : Cell = new Cell();
            let mut a : i32[] = h.buf;
            drop a;
            return h.buf[0];
        }}"
    );
    assert!(codes(&source).contains(&ErrorCode::E0506));
}

#[test]
fn test_read_of_an_alias_after_dropping_the_field_is_refused() {
    let source = format!(
        "{CELL}fn go() : i32 {{
            let mut h : Cell = new Cell();
            let mut a : i32[] = h.buf;
            drop h.buf;
            return a[0];
        }}"
    );
    assert!(codes(&source).contains(&ErrorCode::E0506));
}

#[test]
fn test_alias_of_a_field_the_body_refills_names_the_old_storage() {
    let source = format!(
        "{CELL}fn go() : i32 {{
            let mut h : Cell = new Cell();
            let mut old : i32[] = h.buf;
            h.buf = malloc<i32>(4);
            drop old;
            return h.buf[0];
        }}"
    );
    assert!(codes(&source).is_empty());
}

/// How many stores of `null` into a slot the named function's body carries.
fn slot_clears(program: &HirProgram, function: &str) -> usize {
    count_stmts(program, function, |kind| {
        let HirStmtKind::Expression(expr) = kind else {
            return false;
        };
        let HirExprKind::Assign(assign) = &expr.kind else {
            return false;
        };
        matches!(assign.target, HirLValue::Index { .. })
            && matches!(assign.value.kind, HirExprKind::NullLiteral)
    })
}

#[test]
fn test_drop_of_a_stable_slot_empties_it() {
    let program = analyze_code(
        "fn go(i : i32) : void {
            let mut a : i32[][] = malloc<i32[]>(2);
            a[0] = malloc<i32>(2);
            a[1] = malloc<i32>(2);
            drop a[0];
            drop a[i];
        }",
    )
    .expect("the fixture compiles");
    assert_eq!(
        slot_clears(&program, "go"),
        2,
        "a literal index and a bare-local index both name a slot that can be emptied"
    );
}
