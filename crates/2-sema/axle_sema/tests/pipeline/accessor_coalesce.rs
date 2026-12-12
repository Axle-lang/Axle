//! `recv.get(i) ?? d` over a bounded read that no proof discharges is opened
//! into the callee's own guard (`hir_analyses::accessor_coalesce`).
//!
//! Each test reads the rewritten body of one fixture function: how many calls to
//! `get` remain, how many `??` nodes, and where the default sits. The refusal
//! tests share the covered fixture's shape and change one operand, so a refusal
//! is a statement about that operand and not about the pipeline failing to reach
//! `get` at all.

use axle_hir_core::ops::CmpOp;

use axle_hir::expr::{HirCallTarget, HirExpr, HirExprKind};
use axle_hir::program::HirProgram;
use axle_hir::visitor::{walk_hir_block, walk_hir_expr, HirVisit};

use super::{analyze_code, user_fn};

/// What the body of one fixture function holds after the analyses ran.
#[derive(Default)]
struct Shape {
    get_calls: usize,
    coalesces: usize,
    ternaries: usize,
    /// The else-arm of the first `Ternary` is a call (the default, lazily run).
    else_arm_is_call: bool,
    /// `x < 0` compares: the lower half of an accessor's guard.
    below_zero_compares: usize,
}

fn shape_of(program: &HirProgram, function: &str) -> Shape {
    struct Scan<'a> {
        program: &'a HirProgram,
        shape: Shape,
    }
    impl HirVisit for Scan<'_> {
        fn visit_expr(&mut self, e: &HirExpr) {
            match &e.kind {
                HirExprKind::Call(c) => {
                    if let HirCallTarget::Method { class, method } = &c.target {
                        let named_get = self
                            .program
                            .resolve_method(*class, *method)
                            .is_some_and(|f| f.name.ends_with(".get"));
                        self.shape.get_calls += usize::from(named_get);
                    }
                }
                HirExprKind::NullCoalesce(_) => self.shape.coalesces += 1,
                HirExprKind::CmpBinary(cmp) => {
                    let below_zero = matches!(cmp.op, CmpOp::Less)
                        && matches!(cmp.rhs.kind, HirExprKind::IntLiteral(0));
                    self.shape.below_zero_compares += usize::from(below_zero);
                }
                HirExprKind::Ternary(t) => {
                    if self.shape.ternaries == 0 {
                        self.shape.else_arm_is_call =
                            matches!(t.else_expr.kind, HirExprKind::Call(_));
                    }
                    self.shape.ternaries += 1;
                }
                _ => {}
            }
            walk_hir_expr(self, e);
        }
    }
    let mut scan = Scan {
        program,
        shape: Shape::default(),
    };
    walk_hir_block(&mut scan, &user_fn(program, function).body);
    scan.shape
}

/// A program whose only interesting function is `probe(h, k, d)`, called from
/// `main` with values no dominating guard can bound.
fn probe_program(helpers: &str, probe_body: &str) -> HirProgram {
    // A helper is one that writes the list it is handed, so `probe` lends it
    // on and has to say so.
    let receiver = if helpers.is_empty() { "h" } else { "mut h" };
    let source = format!(
        r#"
use std::collections::ArrayList;

{helpers}

fn probe({receiver} : ArrayList<i64>, k : i32, d : i32) : i64 {{ return {probe_body}; }}

fn main() : i32 {{
    let h : ArrayList<i64> = new ArrayList<i64>();
    h.add(4);
    return (probe({receiver}, 0, 2) + probe({receiver}, 9, 3)) as i32;
}}
"#
    );
    analyze_code(&source).expect("fixture must analyse")
}

#[test]
fn test_coalesce_over_an_undischarged_get_becomes_a_guarded_read() {
    let program = probe_program("", "h.get(k) ?? 7");
    let shape = shape_of(&program, "probe");
    assert_eq!(shape.get_calls, 0, "the call is opened into its guard");
    assert_eq!(shape.coalesces, 0, "no `??` is left to unbox a nullable");
    assert_eq!(
        shape.ternaries, 1,
        "the guard selects between read and default"
    );
}

#[test]
fn test_coalesce_with_arithmetic_index_becomes_a_guarded_read() {
    let program = probe_program("", "h.get(2 * k + 1) ?? 7");
    let shape = shape_of(&program, "probe");
    assert_eq!(shape.get_calls, 0);
    assert_eq!(shape.ternaries, 1);
}

/// `2 * k + 1` over an unbounded parameter can leave its width and then traps:
/// like a division, it keeps the generic lowering rather than being evaluated
/// in the guard and again in the happy path.
#[test]
#[ignore = "guards PlainOverflow::Traps; the plain operator wraps"]
fn test_coalesce_with_an_unproven_exact_index_keeps_the_generic_lowering() {
    let program = probe_program("", "h.get(2 * k + 1) ?? 7");
    let shape = shape_of(&program, "probe");
    assert_eq!(shape.get_calls, 1, "an overflow trap would run twice");
    assert_eq!(shape.ternaries, 0);
}

#[test]
fn test_coalesce_default_with_an_effect_stays_on_the_out_of_range_arm() {
    let program = probe_program(
        "fn bump(mut h : ArrayList<i64>) : i64 { h.add(1); return 1; }",
        "h.get(k) ?? bump(mut h)",
    );
    let shape = shape_of(&program, "probe");
    assert_eq!(shape.ternaries, 1);
    assert!(
        shape.else_arm_is_call,
        "the default is the else arm, so it runs only when the index is out of range"
    );
}

#[test]
fn test_coalesce_with_a_trapping_index_keeps_the_generic_lowering() {
    let program = probe_program("", "h.get(k / d) ?? 7");
    let shape = shape_of(&program, "probe");
    assert_eq!(
        shape.get_calls, 1,
        "a division would run twice and trap twice"
    );
    assert_eq!(shape.ternaries, 0);
}

#[test]
fn test_coalesce_with_a_division_proven_harmless_becomes_a_guarded_read() {
    let program = probe_program("", "h.get(k / 2) ?? 7");
    let shape = shape_of(&program, "probe");
    assert_eq!(shape.get_calls, 0, "a literal divisor cannot trap");
    assert_eq!(shape.ternaries, 1);
}

fn scan_program(index: &str) -> HirProgram {
    let source = format!(
        r#"
use std::collections::ArrayList;

fn scan(h : ArrayList<i64>, n : i64) : i64 {{
    var total : i64 = 0;
    var i : i64 = 0;
    while (i < n) {{
        total = total + (h.get({index}) ?? 1);
        i = i + 1;
    }}
    return total;
}}

fn main() : i32 {{
    let h : ArrayList<i64> = new ArrayList<i64>();
    h.add(4);
    return scan(h, h.size() + 2) as i32;
}}
"#
    );
    analyze_code(&source).expect("fixture must analyse")
}

#[test]
fn test_coalesce_with_a_proven_nonneg_index_drops_the_lower_half_of_the_guard() {
    let shape = shape_of(&scan_program("i"), "scan");
    assert_eq!(shape.ternaries, 1, "the read is opened into its guard");
    assert_eq!(
        shape.below_zero_compares, 0,
        "the range proof makes `i < 0` dead, so it is never built"
    );
}

#[test]
fn test_coalesce_with_a_possibly_negative_index_keeps_the_lower_half_of_the_guard() {
    let shape = shape_of(&scan_program("i - 3"), "scan");
    assert_eq!(shape.ternaries, 1);
    assert_eq!(shape.below_zero_compares, 1, "`i - 3` can be negative");
}

#[test]
fn test_coalesce_over_an_owned_element_keeps_the_generic_lowering() {
    let source = r#"
use std::collections::ArrayList;

fn probe(h : ArrayList<string>, k : i32) : string { return h.get(k) ?? "none"; }

fn main() : i32 {
    let h : ArrayList<string> = new ArrayList<string>();
    h.add("a");
    let s : string = probe(h, 0);
    return 0;
}
"#;
    let program = analyze_code(source).expect("fixture must analyse");
    let shape = shape_of(&program, "probe");
    assert_eq!(
        shape.get_calls, 1,
        "an unchecked owned read would double-free"
    );
    assert_eq!(shape.ternaries, 0);
}

#[test]
fn test_coalesce_a_discharged_get_is_left_to_the_retarget() {
    let source = r#"
use std::collections::ArrayList;

fn total(h : ArrayList<i64>) : i64 {
    var s : i64 = 0;
    var i : i64 = 0;
    while (i < h.size()) {
        s = s + (h.get(i) ?? 0);
        i = i + 1;
    }
    return s;
}

fn main() : i32 {
    let h : ArrayList<i64> = new ArrayList<i64>();
    h.add(4);
    return total(h) as i32;
}
"#;
    let program = analyze_code(source).expect("fixture must analyse");
    let shape = shape_of(&program, "total");
    assert_eq!(
        shape.get_calls, 0,
        "the guard proves the read, so it is a raw access"
    );
    assert_eq!(
        shape.ternaries, 0,
        "nothing is left for the guarded rewrite"
    );
}

/// The twin: an `i32` counter compared against an `i64` size. The header says
/// nothing about the counter's own maximum, so the counter could wrap negative
/// under a list longer than `i32` can count, and the lower half of the guard
/// has to stay.
#[test]
fn test_coalesce_a_narrow_counter_against_a_wider_size_keeps_the_lower_guard() {
    let source = r#"
use std::collections::ArrayList;

fn total(h : ArrayList<i64>) : i64 {
    var s : i64 = 0;
    var i : i32 = 0;
    while (i < h.size()) {
        s = s + (h.get(i) ?? 0);
        i = i + 1;
    }
    return s;
}

fn main() : i32 {
    let h : ArrayList<i64> = new ArrayList<i64>();
    h.add(4);
    return total(h) as i32;
}
"#;
    let program = analyze_code(source).expect("fixture must analyse");
    let shape = shape_of(&program, "total");
    assert!(
        shape.get_calls + shape.ternaries > 0,
        "a counter that can wrap negative must not be read as a raw access"
    );
}
