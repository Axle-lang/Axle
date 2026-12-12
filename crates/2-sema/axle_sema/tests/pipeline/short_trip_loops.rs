//! A counting `while` bounded by a parameter every call site keeps small is kept
//! off the vectoriser, end to end through the real schedule.
//!
//! `factorial(n)` loops `while (i <= n)` from `i = 2`. Its only caller passes
//! `x % MODULUS`, so `nonneg_params` seeds `n` with `[0, MODULUS - 1]` and
//! `short_trip` turns the interval into a ceiling on the trip count. The twins
//! share the source and differ in one number or one call site, so each refusal
//! is read against the acceptance that proves the pass was running.

use axle_hir_core::ops::CmpOp;
use axle_hir_core::verdict::LoopUnrollDirective;

use axle_hir::expr::HirExprKind;
use axle_hir::program::HirProgram;
use axle_hir::stmt::{HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_stmt, HirVisit};

use super::analyze_code;

/// The program under test: `loop_prefix` stands before the `<=` loop, the
/// callers' digit width is `modulus`, and `extra_call` is spliced into `main`.
fn source(modulus: u32, loop_prefix: &str, extra_call: &str) -> String {
    format!(
        r#"
fn factorial(n : i32) : i32 {{
    var f : i32 = 1;
    var i : i32 = 2;
    {loop_prefix}
    while (i <= n) {{
        f = f * i;
        i = i + 1;
    }}
    return f;
}}

fn digit_factorial_sum(n : i32) : i32 {{
    var total : i32 = 0;
    var x : i32 = n;
    while (x > 0) {{
        total = total + factorial(x % {modulus});
        x = x / 10;
    }}
    return total;
}}

fn main() : i32 {{
    return digit_factorial_sum(145) % 256{extra_call};
}}
"#
    )
}

/// The directive of every `while (… <= …)` in the user's functions.
fn directives_of_inclusive_loops(program: &HirProgram) -> Vec<LoopUnrollDirective> {
    struct Collector(Vec<LoopUnrollDirective>);
    impl HirVisit for Collector {
        fn visit_stmt(&mut self, stmt: &HirStmt) {
            if let HirStmtKind::While(w) = &stmt.kind {
                if let HirExprKind::CmpBinary(cmp) = &w.condition.kind {
                    if cmp.op == CmpOp::LessEq {
                        self.0.push(w.meta.unroll_directive);
                    }
                }
            }
            walk_hir_stmt(self, stmt);
        }
    }
    let mut collector = Collector(Vec::new());
    for f in program.iter_user_functions() {
        collector.visit_block(&f.body);
    }
    collector.0
}

fn directives_for(source: &str) -> Vec<LoopUnrollDirective> {
    let program = analyze_code(source).expect("the fixture must analyse");
    directives_of_inclusive_loops(&program)
}

#[test]
fn test_short_trip_parameter_seeded_by_a_remainder_by_ten_is_kept_scalar() {
    assert_eq!(
        directives_for(&source(10, "", "")),
        vec![LoopUnrollDirective::NoVectorize]
    );
}

#[test]
fn test_short_trip_parameter_seeded_by_a_remainder_by_a_hundred_is_left_alone() {
    assert_eq!(
        directives_for(&source(100, "", "")),
        vec![LoopUnrollDirective::Inherit]
    );
}

#[test]
fn test_short_trip_parameter_with_an_unproven_call_site_is_left_alone() {
    // `n` has a second caller whose argument may be negative, so no seed is
    // proven for it and the guard's limit stays unbounded.
    let extra = " + factorial(digit_factorial_sum(3) - 1000)";
    assert_eq!(
        directives_for(&source(10, "", extra)),
        vec![LoopUnrollDirective::Inherit]
    );
}

#[test]
fn test_short_trip_source_annotated_loop_keeps_the_annotation() {
    assert_eq!(
        directives_for(&source(10, "@vectorize(disable)", "")),
        vec![LoopUnrollDirective::Source(
            axle_common::VectorizeHint::Disable
        )]
    );
}
