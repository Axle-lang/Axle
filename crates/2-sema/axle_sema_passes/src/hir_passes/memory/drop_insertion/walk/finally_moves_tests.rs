//! An object given away inside a `finally`, which the walk meets once per exit that
//! crosses it and once where it stands.

use axle_hir::expr::HirExprKind;
use axle_hir::stmt::HirStmtKind;

use crate::tests::{analyze_code_uninlined, count_stmts};

const CARDS: &str =
    "class Card { pub v : i32; Card(v : i32) { self.v = v; } drop() { note(self.v); } }
fn note(v : i32) : void { }
fn eat(own c : Card) : void { }
fn made(n : i32) : Card { return new Card(n); }
";

/// What the exits of `job` write for the objects its `finally` gives away.
#[derive(Debug, PartialEq, Eq)]
struct Written {
    /// The flags set where an object leaves.
    departures: usize,
    /// The releases, each behind the flag of its object.
    releases: usize,
}

/// The program must analyse: a door counted once more at an exit is an internal error.
fn written_in(job: &str) -> Written {
    let program =
        analyze_code_uninlined(&format!("{CARDS}{job}\nfn main() : i32 {{ return 0; }}\n"));
    Written {
        departures: count_stmts(&program, "job", sets_a_flag),
        releases: count_stmts(&program, "job", |kind| {
            matches!(kind, HirStmtKind::DropOwnedObject { .. })
        }),
    }
}

fn sets_a_flag(kind: &HirStmtKind) -> bool {
    let HirStmtKind::Expression(expr) = kind else {
        return false;
    };
    let stored = expr.stored_into_local();
    stored.is_some_and(|(_, value)| matches!(value.kind, HirExprKind::BoolLiteral(true)))
}

/// Each time the `finally` is written, its object leaves once and is released once, unless
/// it left.
fn assert_one_of_each_per_walk(job: &str, walks: usize) {
    let expected = Written {
        departures: walks,
        releases: walks,
    };
    assert_eq!(written_in(job), expected, "{job}");
}

#[test]
fn test_finally_moves_a_return_writes_the_departure_again() {
    assert_one_of_each_per_walk(
        "fn job(n : i32) : i32 {
            try { if (n == 0) { return 1; } } finally { eat(new Card(1)); }
            return 2;
        }",
        2,
    );
    assert_one_of_each_per_walk(
        "fn job(n : i32) : i32 {
            try { if (n == 0) { return 1; } if (n == 1) { return 2; } }
            finally { let t = new Card(1); eat(own t); }
            return 3;
        }",
        3,
    );
}

#[test]
fn test_finally_moves_a_loop_jump_writes_the_departure_again() {
    assert_one_of_each_per_walk(
        "fn job(n : i32) : i32 {
            for (i of 0..n) {
                try { if (i == 1) { continue; } if (i == 2) { break; } }
                finally { eat(new Card(i)); }
            }
            return 3;
        }",
        3,
    );
}

/// The `return` crosses both `try`, so it writes both bodies: each stands twice.
#[test]
fn test_finally_moves_a_return_across_two_finallies_writes_both() {
    assert_one_of_each_per_walk(
        "fn job(n : i32) : i32 {
            try { try { if (n == 0) { return 1; } } finally { eat(new Card(1)); } }
            finally { eat(new Card(2)); }
            return 2;
        }",
        4,
    );
}

/// The object leaves on one path of the `finally` and is released on the other.
#[test]
fn test_finally_moves_an_object_given_away_on_one_path_only() {
    assert_one_of_each_per_walk(
        "fn job(n : i32) : i32 {
            try { if (n == 0) { return 1; } }
            finally { let t = made(n); if (n > 5) { eat(own t); } }
            return 2;
        }",
        2,
    );
}

/// Control: no exit crosses the `try`, so the object always leaves and owes no flag.
#[test]
fn test_finally_moves_a_try_nothing_leaves_writes_no_flag() {
    let job = "fn job(n : i32) : i32 { try { note(n); } finally { eat(new Card(1)); } return 2; }";
    let nothing = Written {
        departures: 0,
        releases: 0,
    };
    assert_eq!(written_in(job), nothing);
}
