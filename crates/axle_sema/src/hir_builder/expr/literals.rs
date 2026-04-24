//! AST literal → HIR literal conversion.
//!
//! Each literal kind maps 1-to-1 to its HirExpr variant with a concrete
//! `HirType`. No scope or context lookups needed; the shape is determined
//! entirely by the literal value.

use super::super::ctx::SemaCtx;
use axle_common::Span;
use axle_hir::{HirExpr, HirExprKind, HirType};

/// Lower an integer literal, honouring an optional target type.
///
/// Audit §2.1 BUG-SEMA-24. The old implementation unconditionally
/// typed every literal as `I32`; any `let n : i64 = 600851475143;`
/// produced a `HirExpr{ ty: I32, kind: IntLiteral(600851475143) }`.
/// Assignability accepted the assignment (`I32 ≤ I64`), so codegen
/// emitted `i32 600851475143` — which wraps to `3851020999` before
/// the subsequent `sext` widens it to i64. Result: the stored value
/// is silently wrong.
///
/// Selection rule:
/// 1. If `target` is a sized integer type (I8 / I16 / I32 / I64),
///    use it. Truncation checks remain assignability's job.
/// 2. Else, if the value exceeds the i32 range, fall back to I64.
/// 3. Else I32 (the historical default, preserved for code that
///    doesn't care and never crosses 2^31).
pub fn int_literal_with_target(
    ctx: &mut SemaCtx,
    value: i64,
    target: Option<&HirType>,
    span: Span,
) -> HirExpr {
    let ty = match target {
        Some(t) if is_sized_int(t) => t.clone(),
        _ if value > i32::MAX as i64 || value < i32::MIN as i64 => HirType::I64,
        _ => HirType::I32,
    };
    ctx.make_expr(span, ty, HirExprKind::IntLiteral(value))
}

/// Backward-compatible wrapper that propagates no target context.
/// Call sites that know the target should invoke
/// [`int_literal_with_target`] directly.
pub fn int_literal(ctx: &mut SemaCtx, value: i64, span: Span) -> HirExpr {
    int_literal_with_target(ctx, value, None, span)
}

fn is_sized_int(t: &HirType) -> bool {
    matches!(t, HirType::I8 | HirType::I16 | HirType::I32 | HirType::I64)
}

pub fn float_literal(ctx: &mut SemaCtx, value: f64, span: Span) -> HirExpr {
    ctx.make_expr(span, HirType::F64, HirExprKind::FloatLiteral(value))
}

pub fn bool_literal(ctx: &mut SemaCtx, value: bool, span: Span) -> HirExpr {
    ctx.make_expr(span, HirType::Bool, HirExprKind::BoolLiteral(value))
}

pub fn char_literal(ctx: &mut SemaCtx, value: char, span: Span) -> HirExpr {
    ctx.make_expr(span, HirType::Char, HirExprKind::CharLiteral(value))
}

pub fn string_literal(ctx: &mut SemaCtx, value: &str, span: Span) -> HirExpr {
    let id = ctx.intern_string(value.to_string());
    ctx.make_expr(span, HirType::String, HirExprKind::StringLiteral(id))
}

pub fn null_literal(ctx: &mut SemaCtx, span: Span) -> HirExpr {
    ctx.make_expr(span, HirType::Nullable(Box::new(HirType::Unit)), HirExprKind::NullLiteral)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_hir::StringId;

    fn sp() -> Span { Span::new(0, 1) }

    #[test]
    fn int_literal_is_i32() {
        let mut ctx = SemaCtx::new();
        let e = int_literal(&mut ctx, 42, sp());
        assert_eq!(e.ty, HirType::I32);
        assert!(matches!(e.kind, HirExprKind::IntLiteral(42)));
    }

    #[test]
    fn int_literal_promotes_to_i64_on_overflow() {
        // 600_851_475_143 > i32::MAX — must become I64 regardless of
        // ambient context so assignability sees a correctly-widened
        // value, not a silently truncated one.
        let mut ctx = SemaCtx::new();
        let e = int_literal(&mut ctx, 600_851_475_143, sp());
        assert_eq!(e.ty, HirType::I64);
        assert!(matches!(e.kind, HirExprKind::IntLiteral(600_851_475_143)));
    }

    #[test]
    fn int_literal_follows_target_when_provided() {
        let mut ctx = SemaCtx::new();
        // Target I64 even for a small value — sema must honour it so
        // the literal's LLVM type matches the declared slot width.
        let e = int_literal_with_target(&mut ctx, 7, Some(&HirType::I64), sp());
        assert_eq!(e.ty, HirType::I64);
    }

    #[test]
    fn int_literal_keeps_i32_when_target_not_integer() {
        let mut ctx = SemaCtx::new();
        // Non-numeric target → fall through to the value-based default.
        let e = int_literal_with_target(&mut ctx, 7, Some(&HirType::Bool), sp());
        assert_eq!(e.ty, HirType::I32);
    }

    #[test]
    fn float_literal_is_f64() {
        let mut ctx = SemaCtx::new();
        let e = float_literal(&mut ctx, 3.14, sp());
        assert_eq!(e.ty, HirType::F64);
        match e.kind {
            HirExprKind::FloatLiteral(v) => assert!((v - 3.14).abs() < 1e-10),
            other => panic!("unexpected: {:?}", other),
        }
    }

    #[test]
    fn bool_literal_is_bool() {
        let mut ctx = SemaCtx::new();
        let e = bool_literal(&mut ctx, true, sp());
        assert_eq!(e.ty, HirType::Bool);
        assert!(matches!(e.kind, HirExprKind::BoolLiteral(true)));
    }

    #[test]
    fn char_literal_is_char() {
        let mut ctx = SemaCtx::new();
        let e = char_literal(&mut ctx, 'a', sp());
        assert_eq!(e.ty, HirType::Char);
        assert!(matches!(e.kind, HirExprKind::CharLiteral('a')));
    }

    #[test]
    fn string_literal_interns_value() {
        let mut ctx = SemaCtx::new();
        let a = string_literal(&mut ctx, "hello", sp());
        let b = string_literal(&mut ctx, "hello", sp());
        assert_eq!(a.ty, HirType::String);
        if let (HirExprKind::StringLiteral(ia), HirExprKind::StringLiteral(ib)) = (&a.kind, &b.kind) {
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
        let mut ctx = SemaCtx::new();
        let e = null_literal(&mut ctx, sp());
        assert_eq!(e.ty, HirType::Nullable(Box::new(HirType::Unit)));
        assert!(matches!(e.kind, HirExprKind::NullLiteral));
    }
}
