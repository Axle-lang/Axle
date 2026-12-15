//! A compound assignment into an element is the read of that element, the
//! operator and the store back, so the vectoriser rewrites it as it rewrites the
//! assignment spelled out. Compiled from source: the front end folds
//! `d[i] = d[i] op v` into the compound form before the vectoriser runs.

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

fn vector_loops(body: &str) -> usize {
    vector_loops_in(&format!(
        "fn update(mut d : f32[], s : f32[], n : i32) : void {{
    for (i of 0..n) {{ {body} }}
}}
"
    ))
}

/// An in-place update of an `i32` element, with `k` a count the loop does not change.
fn integer_update_vector_loops(body: &str) -> usize {
    vector_loops_in(&format!(
        "fn update(mut d : i32[], s : i32[], k : i32, n : i32) : void {{
    for (i of 0..n) {{ {body} }}
}}
"
    ))
}

/// An integer fold into a scalar local.
fn integer_fold_vector_loops(body: &str) -> usize {
    vector_loops_in(&format!(
        "fn update(s : i32[], n : i32) : i32 {{
    var acc : i32 = 0;
    for (i of 0..n) {{ {body} }}
    return acc;
}}
"
    ))
}

fn vector_loops_in(source: &str) -> usize {
    let program = analyze_code(source).expect("the fixture compiles");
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
fn test_autovec_compound_add_into_an_element_is_vectorised() {
    assert!(vector_loops("d[i] += s[i];") > 0);
}

#[test]
fn test_autovec_compound_matches_the_assignment_spelled_out() {
    let compound = vector_loops("d[i] *= s[i];");
    let explicit = vector_loops("d[i] = d[i] * s[i];");
    assert!(
        compound > 0,
        "the compound form is vectorised, not merely equal to the scalar one"
    );
    assert_eq!(compound, explicit);
}

#[test]
fn test_autovec_compound_division_into_an_element_stays_scalar() {
    assert_eq!(vector_loops("d[i] /= s[i];"), 0);
}

/// A compound fold into a scalar local is read as the assignment spelled out.
#[test]
fn test_autovec_compound_bitwise_integer_fold_is_vectorised() {
    assert!(integer_fold_vector_loops("acc ^= s[i];") > 0);
}

#[test]
fn test_autovec_compound_shift_by_a_literal_is_vectorised() {
    for body in ["d[i] <<= 3;", "d[i] >>= 3;", "d[i] >>>= 3;"] {
        assert!(
            integer_update_vector_loops(body) > 0,
            "`{body}` shifts every lane by the same count"
        );
    }
}

#[test]
fn test_autovec_compound_shift_by_an_unchanging_count_is_vectorised() {
    assert!(integer_update_vector_loops("d[i] <<= k;") > 0);
}

#[test]
fn test_autovec_compound_shift_matches_the_assignment_spelled_out() {
    let compound = integer_update_vector_loops("d[i] <<= 2;");
    let explicit = integer_update_vector_loops("d[i] = d[i] << 2;");
    assert!(compound > 0);
    assert_eq!(compound, explicit);
}

#[test]
fn test_autovec_compound_shift_by_a_count_that_varies_per_lane_stays_scalar() {
    assert_eq!(integer_update_vector_loops("d[i] <<= s[i];"), 0);
}
