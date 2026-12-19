//! `T.from`, `T.clamp`, `T.exact`, `T.MIN`, `T.MAX` and `c.code`, lowered.

use axle_hir_core::ops::CastKind;
use axle_hir_core::ty::HirType;

use axle_hir::expr::{HirCastExpr, HirExprKind};

use crate::error::ErrorCode;
use crate::tests::analyze_code;

/// Every cast a program's functions carry, in walk order.
struct Casts {
    casts: Vec<HirCastExpr>,
}

impl axle_hir::visitor::HirVisit for Casts {
    fn visit_expr(&mut self, e: &axle_hir::expr::HirExpr) {
        if let HirExprKind::Cast(c) = &e.kind {
            self.casts.push(c.clone());
        }
        axle_hir::visitor::walk_hir_expr(self, e);
    }
}

/// The single cast the one-function fixture `src` carries.
fn the_cast(src: &str) -> HirCastExpr {
    use axle_hir::visitor::HirVisit;
    let program = analyze_code(src).expect("the fixture compiles");
    let mut seen = Casts { casts: Vec::new() };
    for f in &program.functions {
        seen.visit_block(&f.body);
    }
    assert_eq!(seen.casts.len(), 1, "the fixture carries exactly one cast");
    seen.casts.remove(0)
}

/// Every integer literal the fixture's user function `f` carries, in walk order.
struct IntLiterals {
    values: Vec<i128>,
}

impl axle_hir::visitor::HirVisit for IntLiterals {
    fn visit_expr(&mut self, e: &axle_hir::expr::HirExpr) {
        if let HirExprKind::IntLiteral(value) = &e.kind {
            self.values.push(*value);
        }
        axle_hir::visitor::walk_hir_expr(self, e);
    }
}

fn codes(src: &str) -> Vec<ErrorCode> {
    analyze_code(src)
        .expect_err("the fixture is refused")
        .iter()
        .map(|e| e.code)
        .collect()
}

#[test]
fn test_primitive_members_from_is_nullable_whatever_the_operand() {
    let cast = the_cast("fn f(n : i32) : i8 | null { return i8.from(n); }");
    assert_eq!(cast.kind, CastKind::FallibleIntNarrowing);
    assert_eq!(cast.to, HirType::Nullable(Box::new(HirType::I8)));
}

#[test]
fn test_primitive_members_from_a_float_is_the_float_conversion() {
    let cast = the_cast("fn f(x : f64) : i32 | null { return i32.from(x); }");
    assert_eq!(cast.kind, CastKind::FallibleFloatToInt);
}

#[test]
fn test_primitive_members_clamp_of_a_wider_integer_saturates() {
    let cast = the_cast("fn f(n : i64) : i8 { return i8.clamp(n); }");
    assert_eq!(cast.kind, CastKind::SaturatingIntNarrowing);
}

#[test]
fn test_primitive_members_exact_of_a_wider_integer_keeps_its_check() {
    let cast = the_cast("fn f(n : i64) : i8 { return i8.exact(n); }");
    assert_eq!(cast.kind, CastKind::CheckedIntNarrowing);
}

#[test]
fn test_primitive_members_char_from_reads_a_code_point() {
    let cast = the_cast("fn f(n : i32) : char | null { return char.from(n); }");
    assert_eq!(cast.kind, CastKind::FallibleCodepoint);
}

#[test]
fn test_primitive_members_bounds_are_literals_of_their_type() {
    use axle_hir::visitor::HirVisit;
    let program =
        analyze_code("fn f() : u8 { return u8.MAX; }").expect("the bound is a u8 literal");
    let f = program
        .functions
        .iter()
        .find(|f| f.name == "f")
        .expect("the fixture declares `f`");
    let mut seen = IntLiterals { values: Vec::new() };
    seen.visit_block(&f.body);
    assert_eq!(seen.values, vec![u8::MAX as i128]);
}

#[test]
fn test_primitive_members_non_numeric_argument_is_refused() {
    let found = codes("fn f(s : string) : i8 | null { return i8.from(s); }");
    assert!(found.contains(&ErrorCode::E0815), "{found:?}");
}

#[test]
fn test_primitive_members_wrong_argument_count_is_refused() {
    let found = codes("fn f(n : i32) : i8 | null { return i8.from(n, n); }");
    assert!(found.contains(&ErrorCode::E0817), "{found:?}");
}

#[test]
fn test_primitive_members_unknown_member_is_refused() {
    let unknown = codes("fn f() : i32 { return i32.WIDTH; }");
    assert!(unknown.contains(&ErrorCode::E0816), "{unknown:?}");
    let method = codes("fn f(n : i32) : i32 { return i32.abs(n); }");
    assert!(method.contains(&ErrorCode::E0816), "{method:?}");
}

#[test]
fn test_primitive_members_exact_of_a_float_is_refused() {
    let found = codes("fn f(x : f64) : i32 { return i32.exact(x); }");
    assert!(found.contains(&ErrorCode::E0819), "{found:?}");
}

#[test]
fn test_primitive_members_float_target_is_refused() {
    let found = codes("fn f(n : i32) : f64 { return f64.clamp(n); }");
    assert!(found.contains(&ErrorCode::E0818), "{found:?}");
}

#[test]
fn test_primitive_members_scoped_spelling_lowers_like_the_dot_spelling() {
    let dot = the_cast("fn f(x : i32) : i8 { return i8.exact(x); }");
    let scoped = the_cast("fn f(x : i32) : i8 { return i8::exact(x); }");
    assert_eq!(dot.to, scoped.to);
    assert_eq!(dot.kind, scoped.kind);
}

#[test]
fn test_primitive_members_scoped_unknown_member_is_refused() {
    let found = codes("fn f() : i32 { return i32::NOPE; }");
    assert!(!found.is_empty(), "an unknown member must be refused");
}
