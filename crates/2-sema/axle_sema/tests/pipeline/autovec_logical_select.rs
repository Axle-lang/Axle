//! A test written with `&&`, `||` and `!` over comparisons selects per lane as
//! the nested selects the scalar branches would take, so the loop is vectorised
//! rather than left scalar. A clause the engine cannot evaluate on every lane
//! keeps the loop scalar: the right clause of a short circuit runs on lanes the
//! scalar loop would have skipped. Compiled from source: the shape of the
//! tests is what the front end hands the vectoriser.

use axle_hir::stmt::{HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_stmt, HirVisit};

use super::analyze_code;

/// The vector loops the rewrite built: the `for` loops, which a source
/// written with `for … of` alone does not hold.
#[derive(Default)]
struct VectorLoops {
    found: usize,
}

impl HirVisit for VectorLoops {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if matches!(stmt.kind, HirStmtKind::ForLoop(_)) {
            self.found += 1;
        }
        walk_hir_stmt(self, stmt);
    }
}

/// Vector loops of an `update` that stores through `body` over three buffers.
fn vector_loops(body: &str) -> usize {
    let source = format!(
        "fn update(mut d : i32[], a : i32[], b : i32[], n : i32) : void {{
    for (i of 0..n) {{ {body} }}
}}
"
    );
    let program = analyze_code(&source).expect("the fixture compiles");
    let update = program
        .functions
        .iter()
        .find(|f| f.name == "update")
        .expect("the fixture declares `update`");
    let mut loops = VectorLoops::default();
    loops.visit_block(&update.body);
    loops.found
}

#[test]
fn test_autovec_conjunction_selects_per_lane() {
    assert!(vector_loops("d[i] = a[i] > b[i] && b[i] > 0 ? a[i] : b[i];") > 0);
}

#[test]
fn test_autovec_disjunction_selects_per_lane() {
    assert!(vector_loops("d[i] = a[i] > b[i] || b[i] > 0 ? a[i] : b[i];") > 0);
}

#[test]
fn test_autovec_negation_selects_per_lane() {
    assert!(vector_loops("d[i] = !(a[i] > b[i]) ? a[i] : b[i];") > 0);
}

#[test]
fn test_autovec_negated_conjunction_selects_per_lane() {
    assert!(vector_loops("d[i] = !(a[i] > b[i] && b[i] > 0) ? 1 : 2;") > 0);
}

#[test]
fn test_autovec_three_clauses_select_per_lane() {
    assert!(vector_loops("d[i] = a[i] > b[i] && b[i] > 0 && a[i] < 100 ? 1 : 2;") > 0);
}

#[test]
fn test_autovec_mixed_conjunction_and_disjunction_select_per_lane() {
    assert!(vector_loops("d[i] = (a[i] > b[i] && b[i] > 0) || a[i] < -5 ? 1 : 2;") > 0);
}

#[test]
fn test_autovec_conjunction_in_an_if_else_store_selects_per_lane() {
    let body = "if (a[i] > b[i] && b[i] > 0) { d[i] = 1; } else { d[i] = 2; }";
    assert!(vector_loops(body) > 0);
}

#[test]
fn test_autovec_disjunction_in_an_else_if_chain_selects_per_lane() {
    let body = "if (a[i] > b[i] || b[i] > 10) { d[i] = 1; } \
                else if (a[i] > b[i] && b[i] > 0) { d[i] = 2; } \
                else { d[i] = 3; }";
    assert!(vector_loops(body) > 0);
}

#[test]
fn test_autovec_conjunction_over_a_flag_match_selects_per_lane() {
    let body = "d[i] = match (a[i] > b[i] && b[i] > 0) { true => 1, false => 2 };";
    assert!(vector_loops(body) > 0);
}

#[test]
fn test_autovec_conjunction_matches_the_nested_ternary_spelled_out() {
    let compound = vector_loops("d[i] = a[i] > b[i] && b[i] > 0 ? 1 : 2;");
    let nested = vector_loops("d[i] = a[i] > b[i] ? (b[i] > 0 ? 1 : 2) : 2;");
    assert!(compound > 0);
    assert_eq!(compound, nested);
}

#[test]
fn test_autovec_eight_clauses_still_select_per_lane() {
    let clauses = ["a[i] > 0"; 8].join(" && ");
    assert!(vector_loops(&format!("d[i] = {clauses} ? 1 : 2;")) > 0);
}

#[test]
fn test_autovec_nine_clauses_stay_scalar() {
    let clauses = ["a[i] > 0"; 9].join(" && ");
    assert_eq!(vector_loops(&format!("d[i] = {clauses} ? 1 : 2;")), 0);
}

/// The right clause of `&&` runs only on the lanes the left one lets through,
/// so a load that only it makes is a load the scalar loop may never perform.
#[test]
fn test_autovec_right_clause_loading_a_buffer_nothing_else_reads_stays_scalar() {
    assert_eq!(vector_loops("d[i] = a[i] > 0 && b[i] > 0 ? 1 : 2;"), 0);
}

#[test]
fn test_autovec_right_clause_reading_what_the_left_one_reads_selects_per_lane() {
    assert!(vector_loops("d[i] = a[i] > 0 && a[i] < 100 ? 1 : 2;") > 0);
}

#[test]
fn test_autovec_right_clause_that_may_trap_stays_scalar() {
    let body = "d[i] = a[i] != 0 && 100 / a[i] > 3 ? 1 : 2;";
    assert_eq!(vector_loops(body), 0);
}

#[test]
fn test_autovec_clause_that_is_not_a_comparison_stays_scalar() {
    let source = "fn update(mut d : i32[], a : i32[], flag : bool, n : i32) : void {
    for (i of 0..n) { d[i] = a[i] > 0 && flag ? 1 : 2; }
}
";
    let program = analyze_code(source).expect("the fixture compiles");
    let update = program
        .functions
        .iter()
        .find(|f| f.name == "update")
        .expect("the fixture declares `update`");
    let mut loops = VectorLoops::default();
    loops.visit_block(&update.body);
    assert_eq!(loops.found, 0);
}

#[test]
fn test_autovec_right_clause_calling_a_function_stays_scalar() {
    let source = "fn positive(x : i32) : bool { return x > 0; }
fn update(mut d : i32[], a : i32[], n : i32) : void {
    for (i of 0..n) { d[i] = a[i] > 0 && positive(a[i]) ? 1 : 2; }
}
";
    let program = analyze_code(source).expect("the fixture compiles");
    let update = program
        .functions
        .iter()
        .find(|f| f.name == "update")
        .expect("the fixture declares `update`");
    let mut loops = VectorLoops::default();
    loops.visit_block(&update.body);
    assert_eq!(loops.found, 0);
}
