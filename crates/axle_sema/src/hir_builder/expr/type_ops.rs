//! `expr as T`, `expr is T`, `expr !is T`.
//!
//! The HIR `Cast` variant carries a [`CastKind`] that tells codegen
//! which LLVM instruction to emit (integer widen / truncate /
//! signed-or-unsigned conversion, float-to-int, up / downcast, …).
//! Picking the right kind requires both the source and target types
//! to be known. We classify the simple numeric cases here; anything
//! we can't place confidently falls back to [`CastKind::Reinterpret`]
//! — that's MVP, a dedicated classifier pass will tighten it.
//!
//! `TypeCheck` / `TypeCheckNot` collapse to a single HIR variant
//! with a `negated: bool` flag.

use super::super::ctx::SemaCtx;
use super::super::types::resolve_type;
use super::convert_expression;
use axle_ast::types::AxleType;
use axle_ast::Expression as AstExpression;
use axle_common::Span;
use axle_hir::{CastKind, HirCastExpr, HirExpr, HirExprKind, HirType, HirTypeCheck};

pub fn cast(
    ctx: &mut SemaCtx,
    inner: &AstExpression,
    target: &AxleType,
    span: Span,
) -> HirExpr {
    let source = convert_expression(ctx, inner);
    let to = resolve_type(ctx, target, span);
    let kind = classify_cast(&source.ty, &to);
    ctx.make_expr(span, to.clone(), HirExprKind::Cast(HirCastExpr {
        expr: Box::new(source),
        to,
        kind,
    }))
}

pub fn type_check(
    ctx: &mut SemaCtx,
    inner: &AstExpression,
    against: &AxleType,
    negated: bool,
    span: Span,
) -> HirExpr {
    let source = convert_expression(ctx, inner);
    // `TypeCheck.against` requires a `TypeId`; only user types carry
    // one. Primitive / structural targets (`x is i32`, `x is (int,int)`)
    // are rejected here — audit v5 Phase P: previously fell back to
    // `TypeId::new(0)`, which silently referenced whichever user type
    // happened to occupy that slot.
    let resolved = resolve_type(ctx, against, span);
    let against_id = match resolved {
        HirType::User(id) => id,
        other => {
            ctx.err(crate::error::SemanticError::type_mismatch(
                format!(
                    "`is` / `!is` can only test against a class or struct type, got {:?}",
                    other,
                ),
                span,
            ));
            return ctx.make_error(span, HirType::Bool);
        }
    };
    ctx.make_expr(span, HirType::Bool, HirExprKind::TypeCheck(HirTypeCheck {
        expr: Box::new(source),
        against: against_id,
        negated,
    }))
}

fn classify_cast(from: &HirType, to: &HirType) -> CastKind {
    use HirType::*;
    match (from, to) {
        (I8, I16) | (I8, I32) | (I8, I64) | (I16, I32) | (I16, I64) | (I32, I64) => {
            CastKind::IntWidening
        }
        (I64, I32) | (I64, I16) | (I64, I8) | (I32, I16) | (I32, I8) | (I16, I8) => {
            CastKind::IntTruncation
        }
        (I8, F32) | (I8, F64) | (I16, F32) | (I16, F64) | (I32, F32) | (I32, F64)
        | (I64, F32) | (I64, F64) => CastKind::IntToFloat,
        (F32, I8) | (F32, I16) | (F32, I32) | (F32, I64) | (F64, I8) | (F64, I16)
        | (F64, I32) | (F64, I64) => CastKind::FloatToInt,
        (F32, F64) => CastKind::FloatWidening,
        _ => CastKind::Reinterpret,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_ast::{Expression, ExpressionKind, NodeId};

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn int(v: i64) -> Expression {
        Expression::new(ExpressionKind::IntLiteral(v), sp(), NodeId::new(0))
    }

    #[test]
    fn i32_to_i64_is_widening() {
        let mut ctx = SemaCtx::new();
        let e = cast(&mut ctx, &int(1), &AxleType::I64, sp());
        let HirExprKind::Cast(c) = e.kind else {
            panic!();
        };
        assert_eq!(c.to, HirType::I64);
        assert_eq!(c.kind, CastKind::IntWidening);
    }

    #[test]
    fn i32_to_f64_is_int_to_float() {
        let mut ctx = SemaCtx::new();
        let e = cast(&mut ctx, &int(1), &AxleType::F64, sp());
        let HirExprKind::Cast(c) = e.kind else {
            panic!();
        };
        assert_eq!(c.kind, CastKind::IntToFloat);
    }

    #[test]
    fn unknown_pair_falls_back_to_reinterpret() {
        let mut ctx = SemaCtx::new();
        let e = cast(&mut ctx, &int(1), &AxleType::Boolean, sp());
        let HirExprKind::Cast(c) = e.kind else {
            panic!();
        };
        assert_eq!(c.kind, CastKind::Reinterpret);
    }

    #[test]
    fn type_check_has_bool_type() {
        let mut ctx = SemaCtx::new();
        // Audit v5 Phase P: `type_check` now requires a registered
        // user type as the target; primitive / unresolved targets
        // produce `HirExpr::Error`.
        ctx.naming.types_by_name
            .insert("Animal".into(), axle_hir::TypeId::new(0));
        let ty = AxleType::Named {
            name: "Animal".into(),
            generic_args: vec![],
        };
        let e = type_check(&mut ctx, &int(1), &ty, false, sp());
        assert_eq!(e.ty, HirType::Bool);
        let HirExprKind::TypeCheck(t) = e.kind else {
            panic!();
        };
        assert!(!t.negated);
    }

    #[test]
    fn type_check_not_has_negated_flag() {
        let mut ctx = SemaCtx::new();
        ctx.naming.types_by_name
            .insert("Animal".into(), axle_hir::TypeId::new(0));
        let ty = AxleType::Named {
            name: "Animal".into(),
            generic_args: vec![],
        };
        let e = type_check(&mut ctx, &int(1), &ty, true, sp());
        let HirExprKind::TypeCheck(t) = e.kind else {
            panic!();
        };
        assert!(t.negated);
    }

    #[test]
    fn type_check_against_primitive_emits_error() {
        let mut ctx = SemaCtx::new();
        let e = type_check(&mut ctx, &int(1), &AxleType::I32, false, sp());
        assert!(matches!(e.kind, HirExprKind::Error));
        assert_eq!(ctx.errors.len(), 1);
    }
}
