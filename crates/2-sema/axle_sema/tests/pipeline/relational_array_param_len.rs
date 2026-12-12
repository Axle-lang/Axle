//! An array parameter's length crosses the call: what every caller proves about
//! the buffer it passes is what the callee may assume at entry.
//!
//! Each fixture keeps the callee out of the caller (inlining off), so the access
//! under test sits in a function that only learns the length from its call sites.
//! The positive cases are paired with twins the analysis must refuse: a site that
//! proves a shorter buffer, a site it cannot name, a callee that rebinds the
//! parameter, a literal count past the length. A twin that elided would remove a
//! guard in front of a real out-of-bounds read. Only `relational`'s elisions are
//! counted: a loop's precheck also marks its accesses elided, and traps first.

use axle_hir::program::HirProgram;

use axle_sema::Transform;

use super::analyze_code_without_transforms;
use super::relational_consume::relationally_elided_in;

/// The program lowered as written: inlining would splice the callee into the
/// caller, where the buffer's own length is already known and the cross-call
/// path is never asked. Vectorising would split a loop into a vector body and a
/// scalar tail that starts at `(n / 2) << 1`, a value whose sign no analysis
/// reads, so the tail's access would fail on its lower half instead of the
/// length under test.
fn lowered(source: &str) -> HirProgram {
    analyze_code_without_transforms(
        source,
        &[
            Transform::InlineTrivial,
            Transform::Dce,
            Transform::AutoVectorize,
        ],
    )
    .expect("the fixture lowers without a diagnostic")
}

/// Reads index 7 of a parameter; every caller below passes a buffer of a
/// different known length.
const READ_SEVENTH: &str = r#"
fn last(a : i64[]) : i64 {
    return a[7];
}
"#;

fn with_main(callee: &str, main_body: &str) -> String {
    format!("{callee}\nfn main() : i32 {{\n{main_body}\n}}\n")
}

#[test]
fn test_array_param_len_every_site_passes_a_long_enough_buffer_elides_the_guard() {
    let source = with_main(
        READ_SEVENTH,
        "let a = new i64[8];\n let b = new i64[16];\n return (last(a) + last(b)) as i32;",
    );
    assert_eq!(
        relationally_elided_in(&lowered(&source), "last"),
        1,
        "both sites prove a length of at least 8, so `a[7]` is in range"
    );
}

#[test]
fn test_array_param_len_one_site_with_a_shorter_buffer_keeps_the_guard() {
    let source = with_main(
        READ_SEVENTH,
        "let a = new i64[8];\n let b = new i64[3];\n return (last(a) + last(b)) as i32;",
    );
    assert_eq!(
        relationally_elided_in(&lowered(&source), "last"),
        0,
        "the meet over the sites is a length of 3: `a[7]` can run off `b`"
    );
}

#[test]
fn test_array_param_len_one_site_with_a_buffer_of_unknown_length_keeps_the_guard() {
    let source = with_main(
        &format!("{READ_SEVENTH}\nfn make() : i64[] {{ return new i64[8]; }}\n"),
        "let a = new i64[8];\n return (last(a) + last(make())) as i32;",
    );
    assert_eq!(
        relationally_elided_in(&lowered(&source), "last"),
        0,
        "a site whose buffer the analysis cannot name proves no length at all"
    );
}

#[test]
fn test_array_param_len_callee_that_rebinds_the_parameter_keeps_the_guard() {
    let source = with_main(
        r#"
fn last(mut a : i64[], b : i64[]) : i64 {
    var curA = a;
    curA = b;
    return curA[7];
}
"#,
        "let x = new i64[8];\n let y = new i64[3];\n return last(mut x, y) as i32;",
    );
    assert_eq!(
        relationally_elided_in(&lowered(&source), "last"),
        0,
        "after `a = b` the parameter names the shorter buffer, not the actual's"
    );
}

/// Sums the first `n` cells of `a`.
const SUM_FIRST: &str = r#"
fn sumFirst(a : i64[], n : i32) : i64 {
    var total : i64 = 0;
    for (i of 0..n) {
        total = total + a[i];
    }
    return total;
}
"#;

#[test]
fn test_array_param_len_literal_count_equal_to_the_length_elides_the_guard() {
    let source = with_main(
        SUM_FIRST,
        "let a = new i64[8];\n return sumFirst(a, 8) as i32;",
    );
    assert_eq!(
        relationally_elided_in(&lowered(&source), "sumFirst"),
        1,
        "`n` is 8 and the length is 8 at the only site, so `i < n` bounds `a[i]`"
    );
}

#[test]
fn test_array_param_len_literal_count_past_the_length_keeps_the_guard() {
    let source = with_main(
        SUM_FIRST,
        "let a = new i64[8];\n return sumFirst(a, 9) as i32;",
    );
    assert_eq!(
        relationally_elided_in(&lowered(&source), "sumFirst"),
        0,
        "`n` is 9 against a length of 8: the last iteration reads past the end"
    );
}

#[test]
fn test_array_param_len_literal_count_at_a_second_site_past_the_length_keeps_the_guard() {
    let source = with_main(
        SUM_FIRST,
        "let a = new i64[8];\n let b = new i64[4];\n return (sumFirst(a, 8) + sumFirst(b, 8)) as i32;",
    );
    assert_eq!(
        relationally_elided_in(&lowered(&source), "sumFirst"),
        0,
        "the second site counts 8 cells of a 4-cell buffer"
    );
}
