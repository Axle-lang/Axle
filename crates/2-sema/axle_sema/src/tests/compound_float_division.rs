//! A float `/=` on a place that re-reading is free reaches the divisor proof:
//! it lowers as `place = place / divisor`, whose division node carries the plan
//! `float_divisor` stamps, while the shapes the rewrite must decline stay the
//! single-evaluation compound.

use axle_hir::visitor::{walk_hir_expr, HirVisit};
use axle_hir::{ArithOp, DivGuard, HirExpr, HirExprKind, HirProgram};

use super::{analyze_code_uninlined, user_fn};

/// The compounds and the float-or-integer divisions of one function body.
#[derive(Default)]
struct Shapes {
    compounds: usize,
    division_plans: Vec<DivGuard>,
}

impl HirVisit for Shapes {
    fn visit_expr(&mut self, expr: &HirExpr) {
        match &expr.kind {
            HirExprKind::Compound(_) => self.compounds += 1,
            HirExprKind::ArithBinary(a) if matches!(a.op, ArithOp::Div | ArithOp::Mod) => {
                self.division_plans.push(*a.div_facts().guard);
            }
            _ => {}
        }
        walk_hir_expr(self, expr);
    }
}

fn shapes(program: &HirProgram, function: &str) -> Shapes {
    let mut found = Shapes::default();
    found.visit_block(&user_fn(program, function).body);
    found
}

#[test]
fn test_float_compound_division_after_a_nonzero_test_carries_the_proven_plan() {
    let program = analyze_code_uninlined(
        "fn f(x : f64, d : f64) : f64 {\n\
             let mut y : f64 = x;\n\
             if (d > 0.0) { y /= d; }\n\
             return y;\n\
         }\n",
    );
    let found = shapes(&program, "f");
    assert_eq!(found.compounds, 0, "the float division left the compound");
    assert_eq!(found.division_plans, [DivGuard::ProvenPositiveDivisor]);
}

#[test]
fn test_float_compound_division_without_a_proof_keeps_the_checked_plan() {
    let program = analyze_code_uninlined(
        "fn f(x : f64, d : f64) : f64 {\n\
             let mut y : f64 = x;\n\
             y /= d;\n\
             return y;\n\
         }\n",
    );
    let found = shapes(&program, "f");
    assert_eq!(found.compounds, 0);
    assert_eq!(found.division_plans, [DivGuard::Checked]);
}

#[test]
fn test_float_compound_division_of_an_indexed_place_stays_a_compound() {
    let program = analyze_code_uninlined(
        "fn f(a : f64[], i : i32, d : f64) : f64 {\n\
             a[i] /= d;\n\
             return a[i];\n\
         }\n",
    );
    let found = shapes(&program, "f");
    assert_eq!(found.compounds, 1, "an indexed place is evaluated once");
    assert!(found.division_plans.is_empty());
}

#[test]
fn test_integer_compound_division_stays_a_compound() {
    let program = analyze_code_uninlined(
        "fn f(x : i32, d : i32) : i32 {\n\
             let mut y : i32 = x;\n\
             y /= d;\n\
             return y;\n\
         }\n",
    );
    let found = shapes(&program, "f");
    assert_eq!(found.compounds, 1);
    assert!(found.division_plans.is_empty());
}
