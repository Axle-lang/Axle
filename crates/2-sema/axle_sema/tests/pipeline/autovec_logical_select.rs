//! A test written with `&&`, `||` and `!` over comparisons selects per lane as
//! one mask joined from its clauses, so the loop is vectorised
//! rather than left scalar. A clause the engine cannot evaluate on every lane
//! keeps the loop scalar: the right clause of a short circuit runs on lanes the
//! scalar loop would have skipped. Compiled from source: the shape of the
//! tests is what the front end hands the vectoriser.

use super::loop_shapes::vector_loops_in;

/// A chain long enough that a per-clause copy of the arms would have hit a ceiling.
const LONG_CHAIN_CLAUSES: usize = 16;

/// Vector loops of an `update` that stores through `body` over three buffers.
fn vector_loops(body: &str) -> usize {
    let source = format!(
        "fn update(mut d : i32[], a : i32[], b : i32[], n : i32) : void {{
    for (i of 0..n) {{ {body} }}
}}
"
    );
    vector_loops_in(&source, "update")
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

/// A chain is one mask, not a copy of the arms per clause, so its length
/// costs one operation per clause and has no ceiling to hit.
#[test]
fn test_autovec_a_long_chain_selects_per_lane() {
    let clauses = ["a[i] > 0"; LONG_CHAIN_CLAUSES].join(" && ");
    assert!(vector_loops(&format!("d[i] = {clauses} ? 1 : 2;")) > 0);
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

/// The control of the trapping clause: the same shape with a clause that
/// cannot trap, so the refusal above is the division's and nothing else's.
#[test]
fn test_autovec_right_clause_that_cannot_trap_selects_per_lane() {
    let body = "d[i] = a[i] != 0 && a[i] < 100 ? 1 : 2;";
    assert!(vector_loops(body) > 0);
}

/// A loop-invariant flag is not a comparison the engine can evaluate per lane.
fn flag_clause_loops(second_clause: &str) -> usize {
    let source = format!(
        "fn update(mut d : i32[], a : i32[], flag : bool, n : i32) : void {{
    for (i of 0..n) {{ d[i] = a[i] > 0 && {second_clause} ? 1 : 2; }}
}}
"
    );
    vector_loops_in(&source, "update")
}

#[test]
fn test_autovec_clause_that_is_not_a_comparison_stays_scalar() {
    assert_eq!(flag_clause_loops("flag"), 0);
}

#[test]
fn test_autovec_clause_that_is_a_comparison_beside_a_flag_parameter_selects_per_lane() {
    assert!(flag_clause_loops("a[i] < 100") > 0);
}

/// The right clause calls `positive` or restates the comparison inline.
fn call_clause_loops(second_clause: &str) -> usize {
    let source = format!(
        "fn positive(x : i32) : bool {{ return x > 0; }}
fn update(mut d : i32[], a : i32[], n : i32) : void {{
    for (i of 0..n) {{ d[i] = a[i] > 0 && {second_clause} ? 1 : 2; }}
}}
"
    );
    vector_loops_in(&source, "update")
}

#[test]
fn test_autovec_right_clause_calling_a_function_stays_scalar() {
    assert_eq!(call_clause_loops("positive(a[i])"), 0);
}

#[test]
fn test_autovec_right_clause_restating_the_call_inline_selects_per_lane() {
    assert!(call_clause_loops("a[i] > 0") > 0);
}
