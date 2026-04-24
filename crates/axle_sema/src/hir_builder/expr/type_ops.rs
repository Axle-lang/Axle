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
//! `TypeCheck` (positive) is the only AST variant — `!is` is
//! parsed as `Unary(LogicalNot, TypeCheck(..))` by the infix
//! handler. The `negated` param in the helper is kept for future
//! extensions but only receives `false` from the current parser.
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
    // Audit BUG-SEMA-17: the old classifier fell through to
    // `CastKind::Reinterpret` for *any* pair it didn't recognise, so
    // `42 as bool` and `"x" as i32` both produced a silent LLVM
    // bitcast. Route unclassifiable pairs through a diagnostic and
    // hand back an error-typed node so downstream passes don't
    // cascade.
    let Some(kind) = classify_cast(&source.ty, &to) else {
        let from_p = ctx.pretty_type(&source.ty);
        let to_p = ctx.pretty_type(&to);
        ctx.err(crate::error::SemanticError::invalid_cast(&from_p, &to_p, span));
        return ctx.make_error(span, to);
    };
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
            let found = ctx.pretty_type(&other);
            ctx.err(crate::error::SemanticError::is_op_non_user_type(&found, span));
            return ctx.make_error(span, HirType::Bool);
        }
    };
    ctx.make_expr(span, HirType::Bool, HirExprKind::TypeCheck(HirTypeCheck {
        expr: Box::new(source),
        against: against_id,
        negated,
    }))
}

/// Decide which [`CastKind`] lowers `from → to`, or `None` if the
/// pair isn't a supported cast. Audit BUG-SEMA-17: the old
/// implementation fell through to `CastKind::Reinterpret` for any
/// pair not in the explicit numeric arms, so `42 as bool` and
/// `"x" as i32` passed sema and produced invalid LLVM bitcasts.
/// Now only genuine reinterpret candidates (same-shape identity,
/// pointer ↔ pointer) get `Reinterpret`; everything else yields
/// `None` and the caller emits a diagnostic.
fn classify_cast(from: &HirType, to: &HirType) -> Option<CastKind> {
    use HirType::*;
    // Exact match is a no-op reinterpret — keeps `x as T` a trivial
    // pass-through when `x: T`.
    if from == to {
        return Some(CastKind::Reinterpret);
    }
    let kind = match (from, to) {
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
        // Pointer ↔ pointer is still a Reinterpret — the user is
        // explicitly saying "treat this address as a different
        // pointee type".
        _ if is_pointer_like(from) && is_pointer_like(to) => CastKind::Reinterpret,
        // User class cast — we can't tell upcast / downcast here
        // without the base chain; leave it as Reinterpret and let a
        // future pass refine once inheritance info lands.
        (User(_), User(_)) => CastKind::Reinterpret,
        _ => return None,
    };
    Some(kind)
}

fn is_pointer_like(ty: &HirType) -> bool {
    matches!(
        ty,
        HirType::HeapOwned(_)
            | HirType::HeapShared(_)
            | HirType::Borrow(_)
            | HirType::ArenaRef(_, _)
            | HirType::Nullable(_)
    )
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

    /// Audit BUG-SEMA-17 regression: the old classifier fell through
    /// to `CastKind::Reinterpret` for `int → bool`, which then
    /// produced an invalid LLVM bitcast. Now rejected at sema with a
    /// diagnostic; the HIR node returned is `HirExprKind::Error`.
    #[test]
    fn int_to_bool_cast_is_rejected() {
        let mut ctx = SemaCtx::new();
        let e = cast(&mut ctx, &int(1), &AxleType::Boolean, sp());
        assert!(matches!(e.kind, HirExprKind::Error));
        assert_eq!(ctx.errors.len(), 1);
        assert!(
            ctx.errors[0].message.contains("invalid cast"),
            "expected invalid-cast diagnostic, got: {}",
            ctx.errors[0].message,
        );
    }

    /// Pointer ↔ pointer is still a legitimate Reinterpret — user
    /// is explicitly saying "treat this address as a different
    /// pointee type".
    #[test]
    fn pointer_to_pointer_cast_is_reinterpret() {
        let mut ctx = SemaCtx::new();
        // Resolve_type maps `ptr<i32>` via `AxleType::Pointer`.
        let from_ty = AxleType::Pointer(Box::new(AxleType::I32));
        let to_ty = AxleType::Pointer(Box::new(AxleType::I64));
        let source = Expression::new(
            ExpressionKind::IntLiteral(0),
            sp(),
            NodeId::new(0),
        );
        // Wrap the int in a fake pointer-typed HIR slot by round-
        // tripping through resolve_type. Simpler: verify the
        // classifier directly.
        use crate::hir_builder::types::resolve_type;
        let from = resolve_type(&mut ctx, &from_ty, sp());
        let to = resolve_type(&mut ctx, &to_ty, sp());
        let kind = super::classify_cast(&from, &to).expect("pointer cast should classify");
        assert_eq!(kind, CastKind::Reinterpret);
        // Silence the unused binding warning for `source`.
        let _ = source;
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
