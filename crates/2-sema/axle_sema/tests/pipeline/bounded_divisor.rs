//! A bounded slot as a divisor, end to end: the window a program declares is the
//! one fact about a divisor that holds wherever a later rewrite moves the
//! division, so `div_guard` reads it ahead of `licm`, `cse` and `auto_vectorize`,
//! and `division_cannot_trap` lets them share and lift what it proved.
//!
//! Each fixture pair differs only in the window or in what the body does to the
//! slot, so a verdict that moves is attributable to the one thing that changed.

use axle_hir_core::ops::ArithOp;

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::stmt::{HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};

use super::{analyze_code, user_fn};

/// One non-literal `Div` / `Mod` of the function, in visiting order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Division {
    /// Whether the node sits inside a loop body.
    in_loop: bool,
    /// What `division_cannot_trap` says of the node as the pipeline left it.
    cannot_trap: bool,
}

/// Every division by something that is not a literal, in body order.
#[derive(Default)]
struct Divisions {
    found: Vec<Division>,
    loop_depth: usize,
}

impl HirVisit for Divisions {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        let is_loop = matches!(
            stmt.kind,
            HirStmtKind::ForOf(_)
                | HirStmtKind::ForLoop(_)
                | HirStmtKind::While(_)
                | HirStmtKind::DoWhile(_)
        );
        if is_loop {
            self.loop_depth += 1;
        }
        walk_hir_stmt(self, stmt);
        if is_loop {
            self.loop_depth -= 1;
        }
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::ArithBinary(a) = &expr.kind {
            let divides = matches!(a.op, ArithOp::Div | ArithOp::Mod);
            if divides && a.rhs.as_int_literal().is_none() {
                self.found.push(Division {
                    in_loop: self.loop_depth > 0,
                    cannot_trap: a.division_cannot_trap(),
                });
            }
        }
        walk_hir_expr(self, expr);
    }
}

/// The non-literal divisions of `function` in `source`, after the whole pipeline.
fn divisions(source: &str, function: &str) -> Vec<Division> {
    let program = analyze_code(source).expect("the fixture compiles");
    let mut found = Divisions::default();
    found.visit_block(&user_fn(&program, function).body);
    found.found
}

/// `x / d + x / d` in a loop over a divisor typed `ty`.
fn repeated_division(ty: &str) -> String {
    format!(
        "fn f(x : i32, d : {ty}) : i32 {{\n\
             var acc : i32 = 0;\n\
             for (i of 0..4) {{\n\
                 acc = acc + x / d + x / d + i;\n\
             }}\n\
             return acc;\n\
         }}\n"
    )
}

/// A division in a loop that may run no time, over a divisor typed `ty`.
fn lifted_division(ty: &str) -> String {
    format!(
        "fn f(x : i32, d : {ty}, n : i32) : i32 {{\n\
             var acc : i32 = 0;\n\
             for (i of 0..n) {{\n\
                 let q : i32 = x / d;\n\
                 acc = acc + q + i;\n\
             }}\n\
             return acc;\n\
         }}\n"
    )
}

/// A floor of one proves the divisor cannot fault, and the two divisions of the
/// loop body become one: the share is only taken for a division that cannot
/// trap, so a second `Div` surviving would mean the stamp never reached `cse`.
#[test]
fn test_bounded_divisor_with_a_floor_of_one_fuses_the_repeated_division() {
    let found = divisions(&repeated_division("i32<1..9>"), "f");
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(found.iter().all(|d| d.cannot_trap), "{found:?}");
}

/// The control: a window that contains zero keeps both divisions, both able to
/// trap. Reddens if the floor test were a "window is narrow" test.
#[test]
fn test_bounded_divisor_window_containing_zero_keeps_both_divisions() {
    let found = divisions(&repeated_division("i32<0..9>"), "f");
    assert_eq!(found.len(), 2, "{found:?}");
    assert!(found.iter().all(|d| !d.cannot_trap), "{found:?}");
}

/// A window below zero admits `-1`, hence `INT_MIN / -1`.
#[test]
fn test_bounded_divisor_negative_window_keeps_both_divisions() {
    let found = divisions(&repeated_division("i32<-3..9>"), "f");
    assert_eq!(found.len(), 2, "{found:?}");
    assert!(found.iter().all(|d| !d.cannot_trap), "{found:?}");
}

/// A plain integer states nothing: the shape is the same and no premise exists.
#[test]
fn test_unbounded_divisor_keeps_both_divisions() {
    let found = divisions(&repeated_division("i32"), "f");
    assert_eq!(found.len(), 2, "{found:?}");
    assert!(found.iter().all(|d| !d.cannot_trap), "{found:?}");
}

/// A bounded local, not only a bounded parameter.
#[test]
fn test_bounded_local_divisor_with_a_floor_of_one_fuses_the_repeated_division() {
    let found = divisions(
        "fn f(x : i32, z : i32) : i32 {\n\
             if (z < 1 || z >= 9) { return 0; }\n\
             let d : i32<1..9> = z;\n\
             var acc : i32 = 0;\n\
             for (i of 0..4) {\n\
                 acc = acc + x / d + x / d + i;\n\
             }\n\
             return acc;\n\
         }\n",
        "f",
    );
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(found.iter().all(|d| d.cannot_trap), "{found:?}");
}

/// A slot the body writes is no premise, whatever window it declares: the two
/// divisions around the store are not the same value, so none is shared. (Both
/// are proven at the end of the pipeline, where `range` knows the guard on `k`;
/// what this pins is that nothing proved them early enough to merge them.)
#[test]
fn test_reassigned_bounded_divisor_keeps_both_divisions() {
    let found = divisions(
        "fn f(x : i32, k : i32) : i32 {\n\
             if (k < 1 || k >= 9) { return 0; }\n\
             var d : i32<1..9> = 5;\n\
             var acc : i32 = 0;\n\
             for (i of 0..3) {\n\
                 acc = acc + x / d + x / d;\n\
                 d = k;\n\
             }\n\
             return acc;\n\
         }\n",
        "f",
    );
    assert_eq!(found.len(), 2, "{found:?}");
}

/// An address is the one channel that skips the store check: a slot whose
/// address is taken may hold a value outside its window.
#[test]
fn test_address_taken_bounded_divisor_keeps_both_divisions() {
    let found = divisions(
        "fn f(x : i32) : i32 {\n\
             var d : i32<1..9> = 3;\n\
             var p = &d;\n\
             var acc : i32 = 0;\n\
             for (i of 0..4) {\n\
                 acc = acc + x / d + x / d + i;\n\
             }\n\
             return acc;\n\
         }\n",
        "f",
    );
    assert_eq!(found.len(), 2, "{found:?}");
    assert!(found.iter().all(|d| !d.cannot_trap), "{found:?}");
}

/// Two locals with one name: the division inside the `if` reads the plain one
/// and the one after it the bounded one, so exactly the second is proven.
#[test]
fn test_shadowing_plain_local_does_not_inherit_the_outer_window() {
    let found = divisions(
        "fn f(x : i32, z : i32) : i32 {\n\
             if (z < 1 || z >= 9) { return 0; }\n\
             let k : i32<1..9> = z;\n\
             var acc : i32 = 0;\n\
             if (x == 0) {\n\
                 let k : i32 = x;\n\
                 acc = acc + 100 / k;\n\
             }\n\
             return acc + 100 / k;\n\
         }\n",
        "f",
    );
    let verdicts: Vec<bool> = found.iter().map(|d| d.cannot_trap).collect();
    assert_eq!(verdicts, vec![false, true], "{found:?}");
}

/// `licm` lifts a `let` into the preheader of a loop that may never run, which is
/// only sound for a division that cannot trap anywhere: with a floor of one the
/// division leaves the loop, with a window containing zero it stays under the
/// loop's own test.
#[test]
fn test_loop_division_is_lifted_only_when_the_window_floor_is_one() {
    let proven = divisions(&lifted_division("i32<1..9>"), "f");
    assert_eq!(proven.len(), 1, "{proven:?}");
    assert!(
        !proven[0].in_loop,
        "a proven division is lifted: {proven:?}"
    );
    assert!(proven[0].cannot_trap, "{proven:?}");

    let unproven = divisions(&lifted_division("i32<0..9>"), "f");
    assert_eq!(unproven.len(), 1, "{unproven:?}");
    assert!(
        unproven[0].in_loop,
        "a division that can trap stays under the loop test: {unproven:?}"
    );
    assert!(!unproven[0].cannot_trap, "{unproven:?}");
}

/// The divisor is non-zero only under the loop's own test. That is a fact about
/// a position, so `licm` may not read it: the division stays under the loop test
/// for a plain integer and for a bounded slot the body writes. (`range` proves it
/// non-zero at that node once every motion has run, which is sound there; only
/// the position is pinned here.)
#[test]
fn test_positive_guard_loop_division_stays_in_the_loop() {
    let plain = divisions(
        "fn f(x : i32, start : i32) : i32 {\n\
             var d : i32 = start;\n\
             var acc : i32 = 0;\n\
             while (d > 0) {\n\
                 let q : i32 = x / d;\n\
                 acc = acc + q;\n\
                 d = d - 1;\n\
             }\n\
             return acc;\n\
         }\n",
        "f",
    );
    assert_eq!(plain.len(), 1, "{plain:?}");
    assert!(plain[0].in_loop, "{plain:?}");

    let bounded = divisions(
        "fn f(x : i32, start : i32) : i32 {\n\
             if (start < 0 || start >= 9) { return 0; }\n\
             var d : i32<0..9> = start;\n\
             var acc : i32 = 0;\n\
             while (d > 0) {\n\
                 let q : i32 = x / d;\n\
                 acc = acc + q;\n\
                 d = d - 1;\n\
             }\n\
             return acc;\n\
         }\n",
        "f",
    );
    assert_eq!(bounded.len(), 1, "{bounded:?}");
    assert!(bounded[0].in_loop, "{bounded:?}");
}

/// A lambda capturing a bounded parameter whose window contains zero keeps both
/// divisions of its body able to trap.
#[test]
fn test_lambda_dividing_by_a_captured_zero_window_keeps_both_divisions() {
    let program = analyze_code(
        "fn f(x : i32, d : i32<0..9>) : i32 {\n\
             let g : (i32) => i32 = (y : i32) => y / d + y / d;\n\
             return g(x);\n\
         }\n",
    )
    .expect("the fixture compiles");
    let mut found = Divisions::default();
    for f in program.iter_user_functions() {
        found.visit_block(&f.body);
    }
    assert!(!found.found.is_empty(), "the lambda body holds a division");
    assert!(
        found.found.iter().all(|d| !d.cannot_trap),
        "{:?}",
        found.found
    );
}
