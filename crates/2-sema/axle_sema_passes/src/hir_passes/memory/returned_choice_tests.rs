//! Which returned choices are split, and what each path is left with.

use axle_hir::expr::HirExprKind;
use axle_hir::program::HirFunction;
use axle_hir::stmt::{HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_block, walk_hir_expr, walk_hir_stmt, HirVisit};

use crate::tests::{analyze_code_uninlined, user_fn};

use super::*;

const DECLARATIONS: &str = "
    class Node { pub value : i32; Node(value : i32) { self.value = value; } }
    struct Pair { left : i32; right : i32; }
    enum Slot { Full(Node), Empty }
    fn made(value : i32) : Node { return new Node(value); }
    fn filled(value : i32) : Slot {
        if (value > 0) { return Slot::Full(made(value)); }
        return Slot::Empty;
    }
";

/// How a function leaves.
#[derive(Debug, Default, PartialEq, Eq)]
struct Exits {
    returns: usize,
    choices: usize,
}

impl Exits {
    /// The exits of `pick`, declared as `signature` with `body`.
    fn of(signature: &str, body: &str) -> Self {
        let program =
            analyze_code_uninlined(&format!("{DECLARATIONS} fn pick({signature} {{ {body} }}"));
        Self::of_function(user_fn(&program, "pick"))
    }

    fn of_function(function: &HirFunction) -> Self {
        let mut exits = Exits::default();
        walk_hir_block(&mut exits, &function.body);
        exits
    }
}

impl HirVisit for Exits {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if matches!(stmt.kind, HirStmtKind::Return(_)) {
            self.returns += 1;
        }
        walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        if matches!(expr.kind, HirExprKind::Ternary(_)) {
            self.choices += 1;
        }
        walk_hir_expr(self, expr);
    }
}

fn split_into(returns: usize) -> Exits {
    Exits {
        returns,
        choices: 0,
    }
}

const WHOLE: Exits = Exits {
    returns: 1,
    choices: 1,
};

#[test]
fn test_returned_choice_between_two_locals_leaves_by_two_exits() {
    let exits = Exits::of(
        "c : bool) : Node",
        "let a = made(1); let b = made(2); return c ? a : b;",
    );
    assert_eq!(exits, split_into(2));
}

#[test]
fn test_returned_choice_with_a_choice_in_each_arm_leaves_by_four_exits() {
    let exits = Exits::of(
        "c : bool, d : bool) : Node",
        "let a = made(1); let b = made(2);
         return c ? (d ? a : b) : (d ? made(3) : made(4));",
    );
    assert_eq!(exits, split_into(4));
}

#[test]
fn test_returned_choice_inside_a_loop_and_a_branch_is_split() {
    let exits = Exits::of(
        "c : bool) : Node",
        "for k of 0..4 {
             if (k > 2) { let a = made(k); let b = made(2); return c ? a : b; }
         }
         return made(0);",
    );
    assert_eq!(exits, split_into(3));
}

#[test]
fn test_returned_match_leaves_by_one_exit_per_arm() {
    let exits = Exits::of(
        "k : i32, c : bool) : Node",
        "let a = made(1); let b = made(2);
         return match (k) { 0 => a, 1 => c ? a : b, _ => b };",
    );
    assert_eq!(exits, split_into(4));
}

/// A function may end on its value, with no `return` written.
#[test]
fn test_returned_match_that_ends_a_function_leaves_by_one_exit_per_arm() {
    let exits = Exits::of(
        "k : i32) : Node",
        "let a = made(1); let b = made(2); match (k) { 0 => a, _ => b }",
    );
    assert_eq!(exits, split_into(2));
}

/// `exit` gives no value, so its arm is no exit of the function.
#[test]
fn test_returned_match_with_an_arm_that_never_returns_leaves_by_the_others() {
    let signature = "k : i32) : Node";
    let locals = "let a = made(1); let b = made(2);";
    let arms = "{ 0 => exit(2), 1 => a, _ => b }";

    let returned = Exits::of(signature, &format!("{locals} return match (k) {arms};"));
    assert_eq!(returned, split_into(2));

    let last_value = Exits::of(signature, &format!("{locals} match (k) {arms}"));
    assert_eq!(last_value, split_into(2));
}

/// The arm takes the node out of its enum, which a `return` could not do.
#[test]
fn test_returned_match_that_hands_out_a_payload_stays_whole() {
    let payload = Exits::of(
        "k : i32) : Node",
        "let slot = filled(k);
         return match (slot) { Slot::Full(node) => node, Slot::Empty => made(0) };",
    );
    assert_eq!(payload.returns, 1);
}

/// What an arm reads of its payload to make its result stays in the enum.
#[test]
fn test_returned_match_that_only_reads_a_payload_is_split() {
    let exits = Exits::of(
        "k : i32) : Node",
        "let slot = filled(k);
         return match (slot) { Slot::Full(node) => made(node.value), Slot::Empty => made(0) };",
    );
    assert_eq!(exits, split_into(2));
}

/// No exit owes anything for a number, and the folds read one expression.
#[test]
fn test_returned_choice_between_values_without_storage_stays_whole() {
    let numbers = Exits::of("c : bool, a : i32, b : i32) : i32", "return c ? a : b;");
    assert_eq!(numbers, WHOLE);

    let pairs = Exits::of("c : bool, a : Pair, b : Pair) : Pair", "return c ? a : b;");
    assert_eq!(pairs, WHOLE);
}

/// The choice is an argument, not the result: the call runs once, on one path.
#[test]
fn test_returned_choice_under_a_call_stays_whole() {
    let exits = Exits::of("c : bool) : Node", "return made(c ? 1 : 2);");
    assert_eq!(exits, WHOLE);
}

/// A choice bound to a name is one value with one owner, whichever arm ran.
#[test]
fn test_returned_choice_bound_first_stays_whole() {
    let exits = Exits::of(
        "c : bool) : i32",
        "let picked = c ? made(1) : made(2); return picked.value;",
    );
    assert_eq!(exits, WHOLE);
}
