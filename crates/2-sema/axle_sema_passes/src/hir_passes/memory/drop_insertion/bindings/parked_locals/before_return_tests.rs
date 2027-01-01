//! A name parked on one path and returned on another: what the caller is told.
//!
//! The programs are real and the verdict is the stamp the caller reads. The shapes the
//! language refuses (a name used after it was given away) are built by hand, since no
//! source reaches the analysis with them.

use axle_hir_core::ids::FunctionId;
use axle_hir_core::verdict::ReturnedStorage;

use axle_hir::expr::{HirCallTarget, HirConditional, HirExpr, HirExprKind};
use axle_hir::stmt::{HirBlock, HirIfStmt, HirStmt, HirStmtKind, HirWhileStmt};

use crate::tests as kit;

use super::tests::{
    call, declare, expr, parked, read, returns, sp, statement, store_in_field, ALIAS, BUFFER,
};

const CARDS: &str = "class Card { pub v : i32; Card(v : i32) { self.v = v; } }
class Box { pub c : Card | null; Box() { self.c = null; } }
@inline(never)
fn same(own c : Card) : Card { return c; }
@inline(never)
fn eat(own c : Card) : void { }
@inline(never)
fn tidy() : void { }
@inline(never)
fn risky(n : i32) : void ! Exception { if (n == 3) { throw Exception(\"x\"); } }
";

const MAIN: &str = "fn main() : i32 { let r = f(new Card(1), 1); return r.v; }\n";

/// Whether the caller of `f`, the one function of `body`, owns what it returns.
fn caller_owns_the_result(body: &str) -> bool {
    let program = kit::analyze_code_uninlined(&format!("{CARDS}{body}\n{MAIN}"));
    let verdict = kit::user_fn(&program, "f").returned_storage.value;
    verdict != ReturnedStorage::Unproven
}

/// Asserts that the caller of each `f` owns the result.
fn assert_all_owned(bodies: &[&str]) {
    for body in bodies {
        assert!(caller_owns_the_result(body), "not proven: {body}");
    }
}

#[test]
fn test_before_return_a_name_given_to_a_call_on_another_path_is_the_callers() {
    assert_all_owned(&[
        "fn f(own c : Card, n : i32) : Card { if (n == 0) { return same(own c); } return c; }",
        "fn f(own c : Card, n : i32) : Card { if (n == 0) { return c; } return same(own c); }",
        "fn f(own c : Card, n : i32) : Card { if (n == 0) { eat(own c); return new Card(2); } return c; }",
        "fn f(own c : Card, n : i32) : Card { if (n == 0) { return f(own c, 1); } return c; }",
    ]);
}

#[test]
fn test_before_return_a_choice_hands_its_name_back_in_one_arm_only() {
    assert_all_owned(&[
        "fn f(own c : Card, n : i32) : Card { return n == 0 ? c : same(own c); }",
        "fn f(own c : Card, n : i32) : Card { return match (n) { 0 => c, _ => same(own c) }; }",
        "fn f(own c : Card, n : i32) : Card {
            if (n == 0) { return c; } else if (n == 1) { return same(own c); }
            return new Card(3);
        }",
    ]);
}

/// Each path gives one of the two objects away and returns the other.
#[test]
fn test_before_return_two_names_trade_places_between_two_paths() {
    assert_all_owned(&["fn f(own c : Card, n : i32) : Card {
        let d = new Card(5);
        if (n == 0) { eat(own c); return d; }
        eat(own d);
        return c;
    }"]);
}

#[test]
fn test_before_return_a_name_stored_in_a_field_on_another_path_is_the_callers() {
    assert_all_owned(&[
        "fn f(own c : Card, n : i32) : Card {
            let b = new Box();
            if (n == 0) { b.c = c; return new Card(2); }
            return c;
        }",
        "fn f(own c : Card, n : i32) : Card {
            let d = new Card(4);
            if (n == 0) { let b = new Box(); b.c = d; return c; }
            return d;
        }",
    ]);
}

/// The raise leads to the handler, which returns something else.
#[test]
fn test_before_return_a_path_that_raises_after_giving_the_name_away() {
    assert_all_owned(&["fn f(own c : Card, n : i32) : Card {
        try { if (n == 0) { eat(own c); throw Exception(\"x\"); } risky(n); }
        catch e : Exception { return new Card(3); }
        return c;
    }"]);
}

#[test]
fn test_before_return_a_loop_left_as_soon_as_the_name_is_given_away() {
    assert_all_owned(&["fn f(own c : Card, n : i32) : Card {
        for (i of 0..n) { if (i == 2) { eat(own c); return new Card(i); } }
        return c;
    }"]);
}

/// The object `same` answers with is returned, and `c` is only what it was given.
#[test]
fn test_before_return_what_a_call_takes_is_not_what_the_name_it_fills_holds() {
    assert_all_owned(&["fn f(own c : Card, n : i32) : Card {
        if (n == 0) { let d = same(own c); return d; }
        return c;
    }"]);
}

/// Control: the value may be `c`, and the same statement gives `c` to a call.
#[test]
fn test_before_return_a_name_returned_beside_the_call_that_keeps_it_parks() {
    let kept = call(
        HirCallTarget::Function(FunctionId::new(0)),
        vec![read(BUFFER)],
    );
    let both = expr(HirExprKind::Ternary(HirConditional {
        cond: Box::new(truth()),
        then_expr: Box::new(kept),
        else_expr: Box::new(read(BUFFER)),
    }));
    let found = parked(vec![statement(HirStmtKind::Return(Some(both)))], true);
    assert!(found.contains(BUFFER));
}

/// The second name of an object counts as the first, on each path apart.
#[test]
fn test_before_return_a_second_name_given_away_on_another_path() {
    assert_all_owned(&["fn f(own c : Card, n : i32) : Card {
        let d = c;
        if (n == 0) { eat(own d); return new Card(2); }
        return d;
    }"]);
}

/// Control: the array keeps the object the function returns, on the same path.
#[test]
fn test_before_return_a_name_kept_by_an_array_then_returned_stays_parked() {
    assert!(!caller_owns_the_result(
        "fn f(own c : Card, n : i32) : Card { let kept = [c]; return c; }"
    ));
}

/// Control: a `finally` runs on ways out the graph does not draw, so the body is read as
/// one path. This errs towards a leak.
#[test]
fn test_before_return_a_path_that_cannot_be_followed_keeps_every_name_parked() {
    assert!(!caller_owns_the_result(
        "fn f(own c : Card, n : i32) : Card {
            try { if (n == 0) { eat(own c); return new Card(2); } } finally { tidy(); }
            return c;
        }"
    ));
}

fn truth() -> HirExpr {
    expr(HirExprKind::BoolLiteral(true))
}

fn block(stmts: Vec<HirStmt>) -> HirBlock {
    HirBlock::new(stmts, sp())
}

fn when(stmts: Vec<HirStmt>) -> HirStmt {
    statement(HirStmtKind::If(HirIfStmt {
        condition: truth(),
        then_block: block(stmts),
        else_arm: None,
    }))
}

fn repeat(stmts: Vec<HirStmt>) -> HirStmt {
    statement(HirStmtKind::While(HirWhileStmt {
        condition: truth(),
        body: block(stmts),
        bounds_prechecks: Vec::new(),
        meta: Default::default(),
    }))
}

/// The store falls through to the `return` of the same name.
#[test]
fn test_before_return_a_store_on_a_path_that_goes_on_to_the_return_parks() {
    let found = parked(
        vec![when(vec![store_in_field(BUFFER)]), returns(BUFFER)],
        false,
    );
    assert!(found.contains(BUFFER));
}

/// A later turn of the loop returns what an earlier one stored.
#[test]
fn test_before_return_a_store_after_the_return_in_a_loop_parks() {
    let turn = vec![when(vec![returns(BUFFER)]), store_in_field(BUFFER)];
    assert!(parked(vec![repeat(turn)], false).contains(BUFFER));
}

/// `return alias` hands back the block `buffer` named, through the value `alias` was
/// filled with.
#[test]
fn test_before_return_a_store_before_the_return_of_another_name_of_the_block_parks() {
    let found = parked(
        vec![
            declare(ALIAS, expr(HirExprKind::Local(BUFFER))),
            when(vec![store_in_field(BUFFER)]),
            returns(ALIAS),
        ],
        false,
    );
    assert!(found.contains(BUFFER));
    assert!(found.contains(ALIAS));
}

/// The `break` sits in a value, where the graph draws no edge for it: control reaches
/// the last `return` after the store, and the graph alone would say it does not.
#[test]
fn test_before_return_a_jump_hidden_in_a_value_keeps_the_name_parked() {
    let hidden = expr(HirExprKind::Block(Box::new(block(vec![
        store_in_field(BUFFER),
        statement(HirStmtKind::Break),
    ]))));
    let turn = vec![declare(ALIAS, hidden), statement(HirStmtKind::Return(None))];
    let found = parked(vec![repeat(turn), returns(BUFFER)], false);
    assert!(found.contains(BUFFER));
}

/// The same store with nothing of the name returned after it.
#[test]
fn test_before_return_a_store_no_return_follows_does_not_park() {
    let found = parked(
        vec![
            when(vec![
                store_in_field(BUFFER),
                statement(HirStmtKind::Return(None)),
            ]),
            returns(BUFFER),
        ],
        false,
    );
    assert!(!found.contains(BUFFER));
}
