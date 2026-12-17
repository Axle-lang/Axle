//! A `bool` the loop body binds to a test is a mask: later conditions read it
//! per lane, so the loop is vectorised where the test was written inline.
//! What a mask cannot be — a stored value, a reassigned variable, a number —
//! keeps the loop scalar. Compiled from source: the shape of the `let` is what
//! the front end hands the vectoriser.

use super::loop_shapes::vector_loops_in;

/// A chain long enough that a per-clause copy of the arms would have hit a ceiling.
const LONG_CHAIN_CLAUSES: usize = 24;

/// Vector loops of an `update` whose loop body is `body`, over three buffers
/// and a loop-invariant flag.
fn vector_loops(body: &str) -> usize {
    let source = format!(
        "fn update(mut d : i32[], a : i32[], b : i32[], n : i32, flag : bool) : void {{
    for (i of 0..n) {{ {body} }}
}}
"
    );
    vector_loops_in(&source, "update")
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
    assert!(vector_loops_in(source, "update") > 0);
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
    let clauses = ["a[i] > b[i]"; LONG_CHAIN_CLAUSES].join(" && ");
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
    let body = "if (a[i] > 0) { let m = a[i] > 5; d[i] = m ? 1 : 2; } else { d[i] = 3; }";
    assert_eq!(vector_loops(body), 0);
}

/// The control of the branch-bound mask: the same branches without the `let`,
/// so the refusal above is the binding's and not the branch's.
#[test]
fn test_autovec_branch_without_a_bound_mask_selects_per_lane() {
    let body = "if (a[i] > 0) { d[i] = a[i] > 5 ? 1 : 2; } else { d[i] = 3; }";
    assert!(vector_loops(body) > 0);
}

#[test]
fn test_autovec_mask_joined_with_an_invariant_flag_stays_scalar() {
    assert_eq!(
        vector_loops("let m = a[i] > b[i] && flag; d[i] = m ? 1 : 2;"),
        0
    );
}

/// A right clause that calls `positive`, or restates its test inline.
fn call_clause_loops(second_clause: &str) -> usize {
    let source = format!(
        "fn positive(x : i32) : bool {{ return x > 0; }}
fn update(mut d : i32[], a : i32[], n : i32) : void {{
    for (i of 0..n) {{ let m = a[i] > 0 && {second_clause}; d[i] = m ? 1 : 2; }}
}}
"
    );
    vector_loops_in(&source, "update")
}

#[test]
fn test_autovec_mask_whose_right_clause_calls_a_function_stays_scalar() {
    assert_eq!(call_clause_loops("positive(a[i])"), 0);
}

#[test]
fn test_autovec_mask_whose_right_clause_restates_the_call_inline_selects_per_lane() {
    assert!(call_clause_loops("a[i] > 0") > 0);
}

#[test]
fn test_autovec_mask_whose_comparison_may_trap_stays_scalar() {
    let body = "let m = a[i] / b[i] > 1; d[i] = m ? 1 : 2;";
    assert_eq!(vector_loops(body), 0);
}

/// The control of the trapping comparison: the same mask over an operator that
/// cannot trap, so the refusal above is the division's.
#[test]
fn test_autovec_mask_whose_comparison_cannot_trap_selects_per_lane() {
    let body = "let m = a[i] - b[i] > 1; d[i] = m ? 1 : 2;";
    assert!(vector_loops(body) > 0);
}

#[test]
fn test_autovec_mask_over_wider_lanes_than_the_values_it_selects_stays_scalar() {
    let source = "fn update(mut d : i32[], w : i64[], n : i32) : void {
    for (i of 0..n) { let m = w[i] > 0; d[i] = m ? 1 : 2; }
}
";
    assert_eq!(vector_loops_in(source, "update"), 0);
}

#[test]
fn test_autovec_mask_of_two_lane_types_of_one_width_selects_per_lane() {
    let source = "fn update(mut d : i32[], a : i32[], f : f32[], n : i32) : void {
    for (i of 0..n) { let p = a[i] > 0; let q = f[i] < 1.0; let m = p && q; d[i] = m ? 1 : 2; }
}
";
    assert!(vector_loops_in(source, "update") > 0);
}

#[test]
fn test_autovec_mask_returned_from_the_function_stays_scalar() {
    let source = "fn update(a : i32[], n : i32) : bool {
    var last : bool = false;
    for (i of 0..n) { let m = a[i] > 0; last = m; }
    return last;
}
";
    assert_eq!(vector_loops_in(source, "update"), 0);
}

/// A boolean buffer or an integer buffer receives what the mask selects.
fn mask_store_loops(buffer: &str, value: &str) -> usize {
    let source = format!(
        "fn update(mut out : {buffer}[], a : i32[], n : i32) : void {{
    for (i of 0..n) {{ let m = a[i] > 0; out[i] = {value}; }}
}}
"
    );
    vector_loops_in(&source, "update")
}

#[test]
fn test_autovec_mask_stored_into_a_boolean_buffer_stays_scalar() {
    assert_eq!(mask_store_loops("bool", "m"), 0);
}

#[test]
fn test_autovec_mask_selecting_into_an_integer_buffer_selects_per_lane() {
    assert!(mask_store_loops("i32", "m ? 1 : 2") > 0);
}

#[test]
fn test_autovec_mask_over_a_counted_while_selects_per_lane() {
    let source = "fn update(mut d : i32[], a : i32[], n : i32) : void {
    var i : i32 = 0;
    while (i < n) { let m = a[i] > 0; d[i] = m ? 1 : 2; i = i + 1; }
}
";
    assert!(vector_loops_in(source, "update") > 0);
}
