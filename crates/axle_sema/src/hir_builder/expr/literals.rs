//! AST literal → HIR literal conversion.
//!
//! Each literal kind maps 1-to-1 to its HirExpr variant with a concrete
//! `HirType`. No scope or context lookups needed; the shape is determined
//! entirely by the literal value.

use super::super::ctx::LowerCtx;
use axle_diagnostics::Span;
use axle_hir::{HirExpr, HirExprKind, HirType};

/// Lower an integer literal, honouring an optional target type.
///
/// Selection rule:
/// 1. If `target` is a sized integer type (I8 / I16 / I32 / I64),
///    use it. Truncation checks remain assignability's job.
/// 2. Else, if the value exceeds the i32 range, fall back to I64 —
///    otherwise a literal like `600851475143` would be typed `I32`
///    and silently wrap before being widened at codegen time.
/// 3. Else I32 (the default for code that never crosses 2^31).
pub fn int_literal_with_target(
    ctx: &mut LowerCtx,
    value: i64,
    target: Option<&HirType>,
    span: Span,
) -> HirExpr {
    let ty = match target {
        Some(t) if is_sized_int(t) => t.clone(),
        _ if value > i32::MAX as i64 || value < i32::MIN as i64 => HirType::I64,
        _ => HirType::I32,
    };
    // Audit P.4 (P-CG-12): when the target is a sized int, reject
    // values that don't fit so users get a sema diagnostic with a
    // span. Without this, a `let x : i8 = 1000;` would silently
    // truncate at codegen time.
    if let Some(range) = sized_int_range(&ty) {
        if value < range.0 || value > range.1 {
            ctx.err(crate::error::SemanticError::int_literal_out_of_range(
                value, &ty, range, span,
            ));
        }
    }
    ctx.make_expr(span, ty, HirExprKind::IntLiteral(value))
}

/// Backward-compatible wrapper that propagates no target context.
/// Call sites that know the target should invoke
/// [`int_literal_with_target`] directly.
pub fn int_literal(ctx: &mut LowerCtx, value: i64, span: Span) -> HirExpr {
    int_literal_with_target(ctx, value, None, span)
}

fn is_sized_int(t: &HirType) -> bool {
    matches!(t, HirType::I8 | HirType::I16 | HirType::I32 | HirType::I64)
}

/// Inclusive `(min, max)` range for each sized integer type, in
/// `i64`. Used by [`int_literal_with_target`] to validate that a
/// literal fits the declared target before lowering.
fn sized_int_range(t: &HirType) -> Option<(i64, i64)> {
    Some(match t {
        HirType::I8 => (i8::MIN as i64, i8::MAX as i64),
        HirType::I16 => (i16::MIN as i64, i16::MAX as i64),
        HirType::I32 => (i32::MIN as i64, i32::MAX as i64),
        HirType::I64 => (i64::MIN, i64::MAX),
        _ => return None,
    })
}

pub fn float_literal(ctx: &mut LowerCtx, value: f64, span: Span) -> HirExpr {
    ctx.make_expr(span, HirType::F64, HirExprKind::FloatLiteral(value))
}

pub fn bool_literal(ctx: &mut LowerCtx, value: bool, span: Span) -> HirExpr {
    ctx.make_expr(span, HirType::Bool, HirExprKind::BoolLiteral(value))
}

pub fn char_literal(ctx: &mut LowerCtx, value: char, span: Span) -> HirExpr {
    ctx.make_expr(span, HirType::Char, HirExprKind::CharLiteral(value))
}

pub fn string_literal(ctx: &mut LowerCtx, value: &str, span: Span) -> HirExpr {
    let id = ctx.intern_string(value.to_string());
    ctx.make_expr(span, HirType::String, HirExprKind::StringLiteral(id))
}

pub fn null_literal(ctx: &mut LowerCtx, span: Span) -> HirExpr {
    ctx.make_expr(
        span,
        HirType::Nullable(Box::new(HirType::Unit)),
        HirExprKind::NullLiteral,
    )
}

#[cfg(test)]
#[allow(clippy::approx_constant)]
mod tests {
    use super::*;
    use axle_hir::StringId;

    fn sp() -> Span {
        Span::new(0, 1)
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

    /// Audit P.4: a literal exceeding the declared sized int's
    /// range emits an E0001 diagnostic at the literal's span.
    /// The HIR still carries the literal (so downstream type-
    /// checking has something to work with) but a real compile
    /// fails the build.
    #[test]
    fn int_literal_out_of_range_emits_e0001() {
        let mut ctx = LowerCtx::new();
        let _ = int_literal_with_target(&mut ctx, 1000, Some(&HirType::I8), sp());
        let codes: Vec<_> = ctx.errors.iter().map(|e| e.code).collect();
        assert!(
            codes.contains(&crate::error::ErrorCode::E0001),
            "expected E0001 for i8 := 1000, got {:?}",
            codes
        );
    }

    /// Audit P.4: in-range value produces no diagnostic.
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
