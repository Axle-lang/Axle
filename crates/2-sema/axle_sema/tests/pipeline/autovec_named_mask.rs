//! A `bool` the loop body binds to a test is a mask: later conditions read it
//! per lane, so the loop is vectorised where the test was written inline.
//! What a mask cannot be — a stored value, a reassigned variable, a number —
//! keeps the loop scalar. Compiled from source: the shape of the `let` is what
//! the front end hands the vectoriser.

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

/// The vector loops `source` leaves in its function `name`.
fn loops_in(source: &str, name: &str) -> usize {
    let program = analyze_code(source).expect("the fixture compiles");
    let function = program
        .functions
        .iter()
        .find(|f| f.name == name)
        .expect("the fixture declares the function");
    let mut loops = VectorLoops::default();
    loops.visit_block(&function.body);
    loops.found
}

/// Vector loops of an `update` whose loop body is `body`, over three buffers
/// and a loop-invariant flag.
fn vector_loops(body: &str) -> usize {
    let source = format!(
        "fn update(mut d : i32[], a : i32[], b : i32[], n : i32, flag : bool) : void {{
    for (i of 0..n) {{ {body} }}
}}
"
    );
    loops_in(&source, "update")
}

#[test]
fn test_autovec_named_mask_selects_per_lane() {
    assert!(vector_loops("let m = a[i] > b[i]; d[i] = m ? a[i] : b[i];") > 0);
}

#[test]
fn test_autovec_named_mask_matches_the_inline_test() {
    let named = vector_loops("let m = a[i] > b[i]; d[i] = m ? a[i] : b[i];");
    let inline = vector_loops("d[i] = a[i] > b[i] ? a[i] : b[i];");
    assert!(named > 0);
    assert_eq!(named, inline);
}

#[test]
fn test_autovec_named_mask_read_by_two_conditions_selects_per_lane() {
    let body = "let m = a[i] > b[i]; d[i] = m ? a[i] : b[i]; d[i] = m ? 1 : d[i];";
    assert!(vector_loops(body) > 0);
}

#[test]
fn test_autovec_named_conjunction_selects_per_lane() {
    let body = "let m = a[i] > b[i] && b[i] > 0; d[i] = m ? a[i] : b[i];";
    assert!(vector_loops(body) > 0);
}

#[test]
fn test_autovec_named_disjunction_selects_per_lane() {
    let body = "let m = a[i] > b[i] || b[i] > 0; d[i] = m ? a[i] : b[i];";
    assert!(vector_loops(body) > 0);
}

#[test]
fn test_autovec_negated_named_mask_selects_per_lane() {
    let body = "let m = a[i] > b[i]; d[i] = !m ? a[i] : b[i];";
    assert!(vector_loops(body) > 0);
}

#[test]
fn test_autovec_two_named_masks_join_in_one_condition() {
    let body = "let p = a[i] > b[i]; let q = b[i] > 0; d[i] = p && q ? a[i] : b[i];";
    assert!(vector_loops(body) > 0);
}

#[test]
fn test_autovec_named_mask_in_a_name_negated_then_joined_selects_per_lane() {
    let body = "let p = a[i] > b[i]; let q = !p; d[i] = q || b[i] > 0 ? a[i] : b[i];";
    assert!(vector_loops(body) > 0);
}

#[test]
fn test_autovec_named_mask_guards_a_store() {
    let body = "let m = a[i] > b[i]; if (m) { d[i] = a[i]; } else { d[i] = b[i]; }";
    assert!(vector_loops(body) > 0);
}

#[test]
fn test_autovec_named_mask_of_floats_selects_per_lane() {
    let source = "fn update(mut d : f32[], a : f32[], b : f32[], n : i32) : void {
    for (i of 0..n) { let m = a[i] < b[i]; d[i] = m ? a[i] : b[i]; }
}
";
    assert!(loops_in(source, "update") > 0);
}

/// `m` is bound once and a variable of the loop: reassigning it is a value
/// that changes under the lanes, which no mask names.
#[test]
fn test_autovec_reassigned_flag_stays_scalar() {
    let body = "var m = a[i] > b[i]; m = b[i] > 0; d[i] = m ? a[i] : b[i];";
    assert_eq!(vector_loops(body), 0);
}

/// A flag the loop does not compute from its lanes is a loop-invariant bool,
/// not a mask; it is not a test the engine can broadcast.
#[test]
fn test_autovec_invariant_flag_binding_stays_scalar() {
    assert_eq!(vector_loops("let m = flag; d[i] = m ? a[i] : b[i];"), 0);
}

/// The right clause of a bound `&&` runs only where the left one lets it
/// through: the same rule an inline test follows.
#[test]
fn test_autovec_named_right_clause_loading_a_buffer_nothing_else_reads_stays_scalar() {
    let body = "let m = a[i] > 0 && b[i] > 0; d[i] = m ? 1 : 2;";
    assert_eq!(vector_loops(body), 0);
}

#[test]
fn test_autovec_named_right_clause_reading_what_the_left_one_reads_selects_per_lane() {
    let body = "let m = a[i] > b[i] && b[i] > 0; d[i] = m ? 1 : 2;";
    assert!(vector_loops(body) > 0);
}

// ── the corners of a named mask ───────────────────────────────────────────

#[test]
fn test_autovec_mask_declared_var_but_never_reassigned_selects_per_lane() {
    assert!(vector_loops("var m = a[i] > b[i]; d[i] = m ? a[i] : b[i];") > 0);
}

#[test]
fn test_autovec_alias_of_a_named_mask_selects_per_lane() {
    let body = "let m = a[i] > b[i]; let copy = m; d[i] = copy ? a[i] : b[i];";
    assert!(vector_loops(body) > 0);
}

#[test]
fn test_autovec_double_negation_of_a_named_mask_selects_per_lane() {
    assert!(vector_loops("let m = a[i] > b[i]; d[i] = !!m ? a[i] : b[i];") > 0);
}

#[test]
fn test_autovec_negated_conjunction_bound_to_a_name_selects_per_lane() {
    let body = "let m = !(a[i] > b[i] && b[i] > 0); d[i] = m ? a[i] : b[i];";
    assert!(vector_loops(body) > 0);
}

#[test]
fn test_autovec_named_mask_read_in_a_chain_of_else_ifs_selects_per_lane() {
    let body = "let m = a[i] > b[i]; let p = b[i] > 0;
        if (m && p) { d[i] = 1; } else if (m) { d[i] = 2; } else { d[i] = 3; }";
    assert!(vector_loops(body) > 0);
}

#[test]
fn test_autovec_a_long_chain_bound_to_a_name_selects_per_lane() {
    let clauses = ["a[i] > b[i]"; 24].join(" && ");
    let body = format!("let m = {clauses}; d[i] = m ? 1 : 2;");
    assert!(vector_loops(&body) > 0);
}

/// The mask is bound before the store that changes its input, so the vector
/// loop must keep the bound value, not re-read the buffer where it is used.
#[test]
fn test_autovec_mask_bound_before_a_store_to_its_input_selects_per_lane() {
    let body = "let m = d[i] > b[i]; d[i] = -1; d[i] = m ? b[i] : d[i];";
    assert!(vector_loops(body) > 0);
}

#[test]
fn test_autovec_mask_bound_in_a_branch_stays_scalar() {
    let body = "if (a[i] > 0) { let m = b[i] > 0; d[i] = m ? 1 : 2; } else { d[i] = 3; }";
    assert_eq!(vector_loops(body), 0);
}

#[test]
fn test_autovec_mask_joined_with_an_invariant_flag_stays_scalar() {
    assert_eq!(
        vector_loops("let m = a[i] > b[i] && flag; d[i] = m ? 1 : 2;"),
        0
    );
}

#[test]
fn test_autovec_mask_whose_right_clause_calls_a_function_stays_scalar() {
    let source = "fn positive(x : i32) : bool { return x > 0; }
fn update(mut d : i32[], a : i32[], n : i32) : void {
    for (i of 0..n) { let m = a[i] > 0 && positive(a[i]); d[i] = m ? 1 : 2; }
}
";
    assert_eq!(loops_in(source, "update"), 0);
}

#[test]
fn test_autovec_mask_whose_comparison_may_trap_stays_scalar() {
    let body = "let m = a[i] / b[i] > 1; d[i] = m ? 1 : 2;";
    assert_eq!(vector_loops(body), 0);
}

#[test]
fn test_autovec_mask_over_wider_lanes_than_the_values_it_selects_stays_scalar() {
    let source = "fn update(mut d : i32[], w : i64[], n : i32) : void {
    for (i of 0..n) { let m = w[i] > 0; d[i] = m ? 1 : 2; }
}
";
    assert_eq!(loops_in(source, "update"), 0);
}

#[test]
fn test_autovec_mask_of_two_lane_types_of_one_width_selects_per_lane() {
    let source = "fn update(mut d : i32[], a : i32[], f : f32[], n : i32) : void {
    for (i of 0..n) { let p = a[i] > 0; let q = f[i] < 1.0; let m = p && q; d[i] = m ? 1 : 2; }
}
";
    assert!(loops_in(source, "update") > 0);
}

#[test]
fn test_autovec_mask_returned_from_the_function_stays_scalar() {
    let source = "fn update(a : i32[], n : i32) : bool {
    var last : bool = false;
    for (i of 0..n) { let m = a[i] > 0; last = m; }
    return last;
}
";
    assert_eq!(loops_in(source, "update"), 0);
}

#[test]
fn test_autovec_mask_stored_into_a_boolean_buffer_stays_scalar() {
    let source = "fn update(mut flags : bool[], a : i32[], n : i32) : void {
    for (i of 0..n) { let m = a[i] > 0; flags[i] = m; }
}
";
    assert_eq!(loops_in(source, "update"), 0);
}

#[test]
fn test_autovec_mask_over_a_counted_while_selects_per_lane() {
    let source = "fn update(mut d : i32[], a : i32[], n : i32) : void {
    var i : i32 = 0;
    while (i < n) { let m = a[i] > 0; d[i] = m ? 1 : 2; i = i + 1; }
}
";
    assert!(loops_in(source, "update") > 0);
}
