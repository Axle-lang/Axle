//! A counted `while` is read as the range its counter walks, so it is rewritten
//! exactly as its `for … of` twin is, and it is left alone the moment one
//! premise of that reading fails. Compiled from source: the counter's seed, the
//! step and the test are the shapes the front end produces.

use axle_hir_core::ids::LocalId;

use axle_hir::expr::HirExpr;
use axle_hir::program::{HirFunction, HirProgram};
use axle_hir::stmt::{HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};

use super::analyze_code;

/// The loops a function holds, by kind.
#[derive(Debug, Default, PartialEq, Eq)]
struct LoopCensus {
    for_loops: usize,
    for_ofs: usize,
    whiles: usize,
}

impl HirVisit for LoopCensus {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if matches!(stmt.kind, HirStmtKind::ForLoop(_)) {
            self.for_loops += 1;
        }
        if matches!(stmt.kind, HirStmtKind::ForOf(_)) {
            self.for_ofs += 1;
        }
        if matches!(stmt.kind, HirStmtKind::While(_)) {
            self.whiles += 1;
        }
        walk_hir_stmt(self, stmt);
    }
}

/// The assignments to one local that no loop body holds: where the exit door
/// leaves the counter of a rewritten `while`.
struct AssignmentsOutsideLoops {
    local: LocalId,
    found: usize,
}

impl HirVisit for AssignmentsOutsideLoops {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if stmt.kind.as_loop().is_some() {
            return;
        }
        walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        if expr.written_local() == Some(self.local) {
            self.found += 1;
        }
        walk_hir_expr(self, expr);
    }
}

fn analysed(source: &str) -> HirProgram {
    analyze_code(source).expect("the fixture compiles")
}

fn function<'p>(program: &'p HirProgram, name: &str) -> &'p HirFunction {
    program
        .functions
        .iter()
        .find(|f| f.name == name)
        .unwrap_or_else(|| panic!("no function named {name}"))
}

fn census(source: &str) -> LoopCensus {
    let program = analysed(source);
    let mut census = LoopCensus::default();
    census.visit_block(&function(&program, "scale").body);
    census
}

/// The function `scale` with `body` as its body.
fn scale(body: &str) -> String {
    format!("fn scale(mut d : i32[], s : i32[], n : i32) : void {{\n{body}\n}}\n")
}

/// A counted `while` over `0..n`, and the `for … of` it reads as.
const WHILE_LOOP: &str = "
    var i : i32 = 0;
    while (i < n) {
        d[i] = s[i] + 1;
        i = i + 1;
    }";
const FOR_OF_LOOP: &str = "
    for (i of 0..n) {
        d[i] = s[i] + 1;
    }";

/// The twin pair over an inclusive bound.
const WHILE_LOOP_INCLUSIVE: &str = "
    var i : i32 = 0;
    while (i <= n) {
        d[i] = s[i] + 1;
        i = i + 1;
    }";
const FOR_OF_LOOP_INCLUSIVE: &str = "
    for (i of 0..=n) {
        d[i] = s[i] + 1;
    }";

/// The counted `while` gives the loops its twin gives: a vector main loop and
/// no `while` left. The twin's own rewrite is the control, so a pass that
/// rewrote neither could not pass.
#[test]
fn test_auto_vectorize_counted_while_is_rewritten_as_its_for_of_twin() {
    let counted = census(&scale(WHILE_LOOP));
    let twin = census(&scale(FOR_OF_LOOP));
    assert!(twin.for_loops >= 1, "the twin vectorises: {twin:?}");
    assert_eq!(counted, twin);
    assert_eq!(counted.whiles, 0);
}

#[test]
fn test_auto_vectorize_counted_while_with_an_inclusive_bound_is_rewritten_as_its_twin() {
    let counted = census(&scale(WHILE_LOOP_INCLUSIVE));
    let twin = census(&scale(FOR_OF_LOOP_INCLUSIVE));
    assert!(twin.for_loops >= 1, "the twin vectorises: {twin:?}");
    assert_eq!(counted, twin);
}

/// What the scalar loop leaves in the counter, the rewrite leaves too: the
/// rewritten function sets the counter outside every loop, and the scalar
/// `while` it replaces sets it only inside its own body.
#[test]
fn test_auto_vectorize_counted_while_sets_its_counter_after_the_loops() {
    let counter_assignments = |source: &str| -> usize {
        let program = analysed(source);
        let f = function(&program, "scale");
        let counter = f
            .locals
            .iter()
            .find(|l| l.name == "i")
            .expect("the counter is a local of the function")
            .id;
        let mut outside = AssignmentsOutsideLoops {
            local: counter,
            found: 0,
        };
        outside.visit_block(&f.body);
        outside.found
    };
    assert!(
        counter_assignments(&scale(WHILE_LOOP)) >= 1,
        "the rewritten loop leaves the counter at the end of the range"
    );
    let refused = scale(
        "
    var i : i32 = 0;
    while (i < n) {
        d[i] = s[i] + 1;
        i = i + 2;
    }",
    );
    assert_eq!(
        counter_assignments(&refused),
        0,
        "control: a scalar loop assigns its counter only inside its body"
    );
}

/// Each fixture breaks one premise of the reading; the `while` stays as written.
fn assert_stays_scalar(body: &str, why: &str) {
    let found = census(&scale(body));
    assert_eq!(
        found,
        LoopCensus {
            for_loops: 0,
            for_ofs: 0,
            whiles: 1,
        },
        "{why}"
    );
}

#[test]
fn test_auto_vectorize_counted_while_with_a_continue_before_the_step_stays_scalar() {
    assert_stays_scalar(
        "
    var i : i32 = 0;
    while (i < n) {
        if (s[i] < 0) { continue; }
        d[i] = s[i] + 1;
        i = i + 1;
    }",
        "a `continue` skips the step, so a trip is not a value of the range",
    );
}

#[test]
fn test_auto_vectorize_counted_while_with_a_conditional_step_stays_scalar() {
    assert_stays_scalar(
        "
    var i : i32 = 0;
    while (i < n) {
        d[i] = s[i] + 1;
        if (s[i] > 0) { i = i + 1; }
    }",
        "a step that does not run every trip is no range",
    );
}

#[test]
fn test_auto_vectorize_counted_while_that_writes_its_counter_again_stays_scalar() {
    assert_stays_scalar(
        "
    var i : i32 = 0;
    while (i < n) {
        d[i] = s[i] + 1;
        i = i + 1;
        i = i + 1;
    }",
        "a second write of the counter moves it by two",
    );
}

#[test]
fn test_auto_vectorize_counted_while_stepping_by_two_stays_scalar() {
    assert_stays_scalar(
        "
    var i : i32 = 0;
    while (i < n) {
        d[i] = s[i] + 1;
        i = i + 2;
    }",
        "a step by two visits every other value of the range",
    );
}

#[test]
fn test_auto_vectorize_counted_while_whose_body_writes_its_bound_stays_scalar() {
    assert_stays_scalar(
        "
    var i : i32 = 0;
    var end : i32 = n;
    while (i < end) {
        d[i] = s[i] + 1;
        end = end - 1;
        i = i + 1;
    }",
        "a `while` tests its bound again each trip, a range reads it once",
    );
}

#[test]
fn test_auto_vectorize_counted_while_with_a_statement_between_seed_and_loop_stays_scalar() {
    assert_stays_scalar(
        "
    var i : i32 = 0;
    d[0] = 7;
    while (i < n) {
        d[i] = s[i] + 1;
        i = i + 1;
    }",
        "a statement between the seed and the test may change the counter's first value",
    );
}
