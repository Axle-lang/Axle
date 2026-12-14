//! AST literal → HIR literal conversion.
//!
//! Each literal kind maps 1-to-1 to its HirExpr variant with a concrete
//! `HirType`. No scope or context lookups needed; the shape is determined
//! entirely by the literal value.

use axle_diagnostics::Span;
use axle_hir_core::ty::HirType;

use axle_hir::expr::{HirExpr, HirExprKind};

use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::int_eval::limits;

/// The type an integer literal takes when nothing asks for another: the
/// narrowest of `i32`, `i64`, `u64` that holds `value`.
pub(crate) fn untyped_int_type(value: i128) -> HirType {
    if value > i64::MAX as i128 && value <= u64::MAX as i128 {
        return HirType::U64;
    }

    if value > i32::MAX as i128 || value < i32::MIN as i128 {
        return HirType::I64;
    }
    HirType::I32
}

/// Lower an integer literal, honouring an optional target type.
///
/// Selection rule:
/// 1. If `target` is an integer type, use it. Truncation checks remain
///    assignability's job.
/// 2. Else the value picks the narrowest type on the default ladder that
///    holds it: `i32`, then `i64`, then `u64`. A literal like
///    `600851475143` typed `i32` would silently wrap before being widened
///    at codegen time.
/// 3. Else I32 (the default for code that never crosses 2^31).
///
/// `u64` is on that ladder because it is the only type that holds
/// `[i64::MAX + 1, u64::MAX]`, and a literal there has to be *some* type
/// before any operator can look at it. Without it, `18000000000000000000 - x`
/// is rejected for overflowing `i64` — a value the program never asked to be
/// an `i64`. It changes no existing diagnostic: a declared slot supplies a
/// target, so `let x : i64 = 18446744073709551615;` still takes rule 1 and
/// still reports the out-of-range against `i64`.
pub(crate) fn int_literal_with_target(
    ctx: &mut LowerCtx,
    value: i128,
    target: Option<&HirType>,
    span: Span,
) -> HirExpr {
    let ty = match target {
        Some(t) if t.is_integer() => t.clone(),
        _ => untyped_int_type(value),
    };

    // When the target is a sized int, reject values that don't fit
    // so users get a sema diagnostic with a span. Without this, a
    // `let x : i8 = 1000;` would silently truncate at codegen time.
    if let Some(range) = limits::int_range_of(&ty) {
        if value < range.0 || value > range.1 {
            ctx.err(SemanticError::int_literal_out_of_range(
                value, &ty, range, span,
            ));
        }
    }
    ctx.make_expr(span, ty, HirExprKind::IntLiteral(value))
}

/// Give a bare integer literal the type of the slot it flows into, when the
/// value fits it. Answers whether it did.
///
/// A literal has no type of its own — `255` is whatever the context needs —
/// and a declared slot already says so (`let x : u8 = 255` types the literal
/// `u8`). Every other position a literal reaches with a known target wants the
/// same answer: a call argument, a vector lane, an operand written against a
/// typed value. Without it `xs.add(1)` on an `ArrayList<u32>` is "expected
/// u32, found i32", about a `1` that is whatever it needs to be.
///
/// The value must **fit**, so an out-of-range literal keeps its own type and
/// is reported against the slot rather than silently truncated into it.
///
/// This decides only whether the literal *can* take the type. Whether it
/// *should* is the caller's: a binary operator adopts only against an unsigned
/// counterpart, because against a signed one the existing promotion already
/// accepts the literal and adopting would change what the program computes
/// (`a + 100` on an `i8` yields 200 through `i32`, and -56 if the literal
/// becomes an `i8`). A call argument and a vector lane have no such promotion
/// — the value is passed or stored, not folded into arithmetic — so they adopt
/// against either.
pub(crate) fn adopt_literal_type(e: &mut HirExpr, target: &HirType) -> bool {
    let HirExprKind::IntLiteral(value) = e.kind else {
        return false;
    };

    // A `T | null` slot is compared against, and assigned from, its `T`: the
    // literal is never the `null`. Without the peel, `xs.get(0) != 4000000000`
    // on an `ArrayList<u32>` leaves the literal at its own default width and
    // reads as a comparison between `u32 | null` and `i64`.
    let target = target.peel_nullable();
    let Some(kind) = target.int_kind() else {
        return false;
    };

    if e.ty == *target || !kind.contains(value) {
        return false;
    }
    e.ty = target.clone();
    true
}

/// Lower an integer literal with no target context — the value-based
/// default applies (I64 above the i32 range, I32 otherwise). Call
/// sites that know the declared slot type call
/// [`int_literal_with_target`] directly.
pub(crate) fn int_literal(ctx: &mut LowerCtx, value: i128, span: Span) -> HirExpr {
    int_literal_with_target(ctx, value, None, span)
}

/// Lower a float literal, honouring an optional target type.
///
/// A bare float literal defaults to `f64`. When the declared slot is
/// `f32`, the literal adopts that width instead, so an `f32` binding
/// (`let x : f32 = 1.5`) or a typed array fill (`f32[N]` / `f32[N](1.5)`)
/// carries `f32` rather than defaulting to `f64` and tripping a spurious
/// `f64 vs f32` mismatch at the declaration site.
pub(crate) fn float_literal_with_target(
    ctx: &mut LowerCtx,
    value: f64,
    target: Option<&HirType>,
    span: Span,
) -> HirExpr {
    let ty = match target.map(HirType::peel_nullable) {
        Some(HirType::F32) => HirType::F32,
        _ => HirType::F64,
    };
    ctx.make_expr(span, ty, HirExprKind::FloatLiteral(value))
}

/// Give an already-lowered float literal the width of the `f32` slot it flows
/// into — the rule [`float_literal_with_target`] applies when the slot is
/// known at lowering. Answers whether it did; any other expression, and any
/// other target, is left as it is.
pub(crate) fn adopt_float_literal_width(e: &mut HirExpr, target: &HirType) -> bool {
    let is_float_literal = matches!(e.kind, HirExprKind::FloatLiteral(_));

    if !is_float_literal || *target != HirType::F32 || e.ty == HirType::F32 {
        return false;
    }
    e.ty = HirType::F32;
    true
}

/// [`adopt_float_literal_width`] for a literal the `f32` holds exactly — the
/// answer-preserving half, for an operator that folds nothing into a wider
/// result. A constant that rounds in `f32` (`0.1`) keeps its own width, because
/// comparing against the rounded value is a different question.
pub(crate) fn adopt_exact_float_literal_width(e: &mut HirExpr, target: &HirType) -> bool {
    if target.peel_nullable() != &HirType::F32 || !e.is_exact_in_single_precision() {
        return false;
    }
    adopt_float_literal_width(e, &HirType::F32)
}

/// Lower a float literal with no target context — defaults to `f64`.
/// Call sites that know the declared slot type call
/// [`float_literal_with_target`] directly.
pub(crate) fn float_literal(ctx: &mut LowerCtx, value: f64, span: Span) -> HirExpr {
    float_literal_with_target(ctx, value, None, span)
}

pub(crate) fn bool_literal(ctx: &mut LowerCtx, value: bool, span: Span) -> HirExpr {
    ctx.make_expr(span, HirType::Bool, HirExprKind::BoolLiteral(value))
}

pub(crate) fn char_literal(ctx: &mut LowerCtx, value: char, span: Span) -> HirExpr {
    ctx.make_expr(span, HirType::Char, HirExprKind::CharLiteral(value))
}

pub(crate) fn string_literal(ctx: &mut LowerCtx, value: &str, span: Span) -> HirExpr {
    let id = ctx.intern_string(value.to_string());
    ctx.make_expr(span, HirType::String, HirExprKind::StringLiteral(id))
}

/// Lower a bare `null` literal.
///
/// Typed `Nullable<Unit>` — the floor of the nullable lattice. A bare
/// `null` carries no target class, so assignability coerces this floor
/// up to the target's `Nullable<T>` / nullable pointer at the use site
/// (`let p : Foo? = null;`). The `Unit` payload is the "no concrete
/// pointee yet" sentinel, never a real `Unit` value.
pub(crate) fn null_literal(ctx: &mut LowerCtx, span: Span) -> HirExpr {
    ctx.make_expr(
        span,
        HirType::Nullable(Box::new(HirType::Unit)),
        HirExprKind::NullLiteral,
    )
}

#[cfg(test)]
#[allow(clippy::approx_constant)]
mod tests {
    use axle_hir_core::ids::StringId;

    use super::*;
    use crate::error::ErrorCode;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    // Source-level boundaries. The refusal of `128` in an `i8` slot is the proof
    // that the helper sees the range check; the accepted neighbours below it
    // pin the edge from the other side.
    fn e0001_count(source: &str) -> usize {
        crate::tests::analyze_code_recovering(source)
            .1
            .iter()
            .filter(|e| e.code == ErrorCode::E0001)
            .count()
    }

    #[test]
    fn test_i8_literal_128_in_a_local_is_refused_e0001() {
        assert_eq!(e0001_count("fn main() : void { let x : i8 = 128; }"), 1);
    }

    #[test]
    fn test_i8_literal_127_in_a_local_is_silent() {
        assert_eq!(e0001_count("fn main() : void { let x : i8 = 127; }"), 0);
    }

    #[test]
    fn test_i8_literal_minus_128_in_a_local_is_silent() {
        assert_eq!(e0001_count("fn main() : void { let x : i8 = -128; }"), 0);
    }

    #[test]
    fn test_i8_literal_minus_129_in_a_local_is_refused_e0001() {
        assert_eq!(e0001_count("fn main() : void { let x : i8 = -129; }"), 1);
    }

    #[test]
    fn test_u8_literal_256_in_a_local_is_refused_e0001() {
        assert_eq!(e0001_count("fn main() : void { let x : u8 = 256; }"), 1);
    }

    #[test]
    fn test_u8_literal_255_in_a_local_is_silent() {
        assert_eq!(e0001_count("fn main() : void { let x : u8 = 255; }"), 0);
    }

    #[test]
    fn test_i8_global_literal_128_is_refused_e0001() {
        assert_eq!(e0001_count("const g : i8 = 128; fn main() : void { }"), 1);
    }

    #[test]
    fn test_i32_literal_at_i32_max_in_a_local_is_silent() {
        assert_eq!(
            e0001_count("fn main() : void { let x : i32 = 2147483647; }"),
            0
        );
    }

    #[test]
    fn test_i64_literal_at_i64_max_in_a_local_is_silent() {
        assert_eq!(
            e0001_count("fn main() : void { let x : i64 = 9223372036854775807; }"),
            0
        );
    }

    #[test]
    fn int_literal_is_i32() {
        let mut ctx = LowerCtx::new();
        let e = int_literal(&mut ctx, 42, sp());
        assert_eq!(e.ty, HirType::I32);
        assert!(matches!(e.kind, HirExprKind::IntLiteral(42)));
    }

    #[test]
    fn int_literal_promotes_to_i64_on_overflow() {
        // 600_851_475_143 > i32::MAX — must become I64 regardless of
        // ambient context so assignability sees a correctly-widened
        // value, not a silently truncated one.
        let mut ctx = LowerCtx::new();
        let e = int_literal(&mut ctx, 600_851_475_143, sp());
        assert_eq!(e.ty, HirType::I64);
        assert!(matches!(e.kind, HirExprKind::IntLiteral(600_851_475_143)));
    }

    /// A literal exceeding the declared sized int's range
    /// emits an E0001 diagnostic at the literal's span. The HIR
    /// still carries the literal (so downstream type-checking has
    /// something to work with) but a real compile fails the build.
    #[test]
    fn int_literal_out_of_range_emits_e0001() {
        let mut ctx = LowerCtx::new();
        let _ = int_literal_with_target(&mut ctx, 1000, Some(&HirType::I8), sp());
        let codes: Vec<_> = ctx.errors.iter().map(|e| e.code).collect();
        assert!(
            codes.contains(&ErrorCode::E0001),
            "expected E0001 for i8 := 1000, got {:?}",
            codes
        );
    }

    /// In-range value produces no diagnostic.
    #[test]
    fn int_literal_in_range_is_silent() {
        let mut ctx = LowerCtx::new();
        let _ = int_literal_with_target(&mut ctx, 100, Some(&HirType::I8), sp());
        assert!(
            ctx.errors.is_empty(),
            "in-range i8 := 100 must not emit; got {:?}",
            ctx.errors
        );
    }

    #[test]
    fn int_literal_follows_target_when_provided() {
        let mut ctx = LowerCtx::new();
        // Target I64 even for a small value — sema must honour it so
        // the literal's LLVM type matches the declared slot width.
        let e = int_literal_with_target(&mut ctx, 7, Some(&HirType::I64), sp());
        assert_eq!(e.ty, HirType::I64);
    }

    #[test]
    fn int_literal_keeps_i32_when_target_not_integer() {
        let mut ctx = LowerCtx::new();
        // Non-numeric target → fall through to the value-based default.
        let e = int_literal_with_target(&mut ctx, 7, Some(&HirType::Bool), sp());
        assert_eq!(e.ty, HirType::I32);
    }

    #[test]
    fn float_literal_is_f64() {
        let mut ctx = LowerCtx::new();
        let e = float_literal(&mut ctx, 3.14, sp());
        assert_eq!(e.ty, HirType::F64);
        match e.kind {
            HirExprKind::FloatLiteral(v) => assert!((v - 3.14).abs() < 1e-10),
            other => panic!("unexpected: {:?}", other),
        }
    }

    /// An `f32` target re-types the literal to `f32` — the raison
    /// d'être of `float_literal_with_target` (avoids a spurious
    /// `f64 vs f32` mismatch at the declaration site).
    #[test]
    fn test_float_literal_follows_f32_target() {
        let mut ctx = LowerCtx::new();
        let e = float_literal_with_target(&mut ctx, 1.5, Some(&HirType::F32), sp());
        assert_eq!(e.ty, HirType::F32);
    }

    /// Any non-`f32` target keeps the `f64` default.
    #[test]
    fn test_float_literal_defaults_f64_for_non_f32_target() {
        let mut ctx = LowerCtx::new();
        let e = float_literal_with_target(&mut ctx, 1.5, Some(&HirType::I32), sp());
        assert_eq!(e.ty, HirType::F64);
    }

    #[test]
    fn bool_literal_is_bool() {
        let mut ctx = LowerCtx::new();
        let e = bool_literal(&mut ctx, true, sp());
        assert_eq!(e.ty, HirType::Bool);
        assert!(matches!(e.kind, HirExprKind::BoolLiteral(true)));
    }

    #[test]
    fn char_literal_is_char() {
        let mut ctx = LowerCtx::new();
        let e = char_literal(&mut ctx, 'a', sp());
        assert_eq!(e.ty, HirType::Char);
        assert!(matches!(e.kind, HirExprKind::CharLiteral('a')));
    }

    #[test]
    fn string_literal_interns_value() {
        let mut ctx = LowerCtx::new();
        let a = string_literal(&mut ctx, "hello", sp());
        let b = string_literal(&mut ctx, "hello", sp());
        assert_eq!(a.ty, HirType::String);
        if let (HirExprKind::StringLiteral(ia), HirExprKind::StringLiteral(ib)) = (&a.kind, &b.kind)
        {
            assert_eq!(ia, ib);
            assert_eq!(ctx.program.string(*ia), "hello");
        } else {
            panic!("expected StringLiteral kinds");
        }
        let c = string_literal(&mut ctx, "world", sp());
        if let HirExprKind::StringLiteral(ic) = c.kind {
            if let HirExprKind::StringLiteral(ia) = a.kind {
                assert_ne!(ia, ic);
            }
            assert_eq!(ic, StringId::new(1));
        } else {
            panic!("expected StringLiteral");
        }
    }

    #[test]
    fn null_literal_is_nullable_unit() {
        let mut ctx = LowerCtx::new();
        let e = null_literal(&mut ctx, sp());
        assert_eq!(e.ty, HirType::Nullable(Box::new(HirType::Unit)));
        assert!(matches!(e.kind, HirExprKind::NullLiteral));
    }
}
