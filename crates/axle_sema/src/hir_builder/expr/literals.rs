//! AST literal → HIR literal conversion.
//!
//! Audit §5.1 table — each literal kind maps 1-to-1 to its HirExpr
//! variant with a concrete `HirType`. No scope or context lookups
//! needed; the shape is determined entirely by the literal value.
//!
//! Type rules (Axle spec + audit §3.2):
//! - `IntLiteral`   → `HirType::I32`   (wider literals get widened
//!   contextually by the surrounding expression; MVP hard-codes i32)
//! - `FloatLiteral` → `HirType::F64`
//! - `BoolLiteral`  → `HirType::Bool`
//! - `CharLiteral`  → `HirType::Char`
//! - `StringLiteral`→ `HirType::String`, value interned on program
//! - `NullLiteral`  → `HirType::Nullable(Unit)` as placeholder; the
//!   inner type is refined by the enclosing context (assignment
//!   target, function parameter) in a later pass.

use super::super::ctx::SemaCtx;
use axle_common::Span;
use axle_hir::{HirExpr, HirExprKind, HirType};

pub fn int_literal(ctx: &mut SemaCtx, value: i64, span: Span) -> HirExpr {
    HirExpr::new(
        ctx.alloc_hir_node_id(),
        span,
        HirType::I32,
        HirExprKind::IntLiteral(value),
    )
}

pub fn float_literal(ctx: &mut SemaCtx, value: f64, span: Span) -> HirExpr {
    HirExpr::new(
        ctx.alloc_hir_node_id(),
        span,
        HirType::F64,
        HirExprKind::FloatLiteral(value),
    )
}

pub fn bool_literal(ctx: &mut SemaCtx, value: bool, span: Span) -> HirExpr {
    HirExpr::new(
        ctx.alloc_hir_node_id(),
        span,
        HirType::Bool,
        HirExprKind::BoolLiteral(value),
    )
}

pub fn char_literal(ctx: &mut SemaCtx, value: char, span: Span) -> HirExpr {
    HirExpr::new(
        ctx.alloc_hir_node_id(),
        span,
        HirType::Char,
        HirExprKind::CharLiteral(value),
    )
}

pub fn string_literal(ctx: &mut SemaCtx, value: &str, span: Span) -> HirExpr {
    let id = ctx.intern_string(value.to_string());
    HirExpr::new(
        ctx.alloc_hir_node_id(),
        span,
        HirType::String,
        HirExprKind::StringLiteral(id),
    )
}

pub fn null_literal(ctx: &mut SemaCtx, span: Span) -> HirExpr {
    HirExpr::new(
        ctx.alloc_hir_node_id(),
        span,
        HirType::Nullable(Box::new(HirType::Unit)),
        HirExprKind::NullLiteral,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_hir::StringId;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    #[test]
    fn int_literal_is_i32() {
        let mut ctx = SemaCtx::new();
        let e = int_literal(&mut ctx, 42, sp());
        assert_eq!(e.ty, HirType::I32);
        assert!(matches!(e.kind, HirExprKind::IntLiteral(42)));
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
        // Same bytes → same StringId.
        if let (HirExprKind::StringLiteral(ia), HirExprKind::StringLiteral(ib)) = (&a.kind, &b.kind)
        {
            assert_eq!(ia, ib);
            assert_eq!(ctx.program.string(*ia), "hello");
        } else {
            panic!("expected StringLiteral kinds");
        }

        // Different bytes → different StringId.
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
