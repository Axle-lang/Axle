//! Convert an AST expression used as an assignment target into a
//! [`HirLValue`].
//!
//! The HIR restricts the shapes allowed on the left of `=` / `+=`:
//! locals, parameters, field accesses, index accesses, and
//! dereferences. An AST expression that doesn't match these forms
//! pushes a diagnostic and returns `HirLValue::Error` — no sentinel
//! `TypeId(0)` or `LocalId(0)` flows into codegen (C-06).

use super::super::ctx::LowerCtx;
use super::super::scope::SymbolKind;
use super::access::self_field_ref;
use super::convert_expression;
use crate::error::SemanticError;
use axle_ast::{Expression as AstExpression, ExpressionKind, Mutability};
use axle_diagnostics::Span;
use axle_hir::{HirExpr, HirExprKind, HirLValue};

pub fn convert(ctx: &mut LowerCtx, expr: &AstExpression) -> HirLValue {
    match &expr.kind {
        ExpressionKind::Identifier(name) => match ctx.scope.lookup(name).cloned() {
            Some(sym) => {
                // Reject writes through a `const` binding. Ported from
                // legacy pass2_resolution::expr_assignment — assignment
                // (`x = v`, `x += v`, `x++`) of an immutable local is
                // E0004. Method-param mutability is driven by
                // `OwnershipKind`: only `mut<T>` makes it Mutable; the
                // rest (Borrowed / Owned / Shared) → Const.
                if matches!(sym.mutability, Mutability::Const) {
                    ctx.err(SemanticError::immutable_assignment(name, expr.span));
                }
                match sym.kind {
                    SymbolKind::Local(id) => HirLValue::Local(id),
                    SymbolKind::Param(id) => HirLValue::Param(id),
                }
            }
            None => {
                // Inside a class method, a bare name that isn't a
                // local/param may still be an implicit `self.field`
                // write (mirror of the rvalue fallback in
                // `identifier::check`).
                if let Some(lv) = try_self_field_lvalue(ctx, name, expr.span) {
                    return lv;
                }
                ctx.err(SemanticError::undefined_variable(name, expr.span));
                HirLValue::Error
            }
        },
        ExpressionKind::FieldAccess { object, field } => {
            let receiver = convert_expression(ctx, object);
            // Reject `<temporary>.field = …` where the receiver is a
            // by-value expression with no backing storage (struct
            // literal, call result, …). Codegen would spill the
            // value into a fresh alloca and the write would be
            // discarded at end of function — silent data loss.
            // Pointer wrappers and rooted lvalues (Local / Param /
            // This / Field / Index / Deref / Global) keep working.
            if !receiver.ty.is_pointer_like() && !has_addressable_root(&receiver) {
                ctx.err(SemanticError::cannot_mutate_temporary_field(expr.span));
                return HirLValue::Error;
            }
            let origin = super::access::receiver_type_id(&receiver.ty);
            // F-29: destructure `origin` first so the success arm holds
            // the id directly — no `unwrap` whose invariant is "origin
            // was Some when lookup_field returned Some".
            match origin {
                Some(id) => match super::access::lookup_field(ctx, id, field) {
                    Some((index, _ty)) => HirLValue::Field {
                        receiver: Box::new(receiver),
                        index,
                        origin: id,
                    },
                    None => {
                        ctx.err(SemanticError::field_not_found(
                            &ctx.pretty_type_id(id),
                            field,
                            expr.span,
                        ));
                        HirLValue::Error
                    }
                },
                None => {
                    ctx.err(SemanticError::field_not_found(
                        "(non-object type)",
                        field,
                        expr.span,
                    ));
                    HirLValue::Error
                }
            }
        }
        ExpressionKind::IndexAccess { object, index } => {
            let receiver = convert_expression(ctx, object);
            let idx = convert_expression(ctx, index);
            // Mirror the rvalue bounds check on the write path so
            // `arr[i] = …` is rejected for the same provable cases.
            super::super::bounds::check_index_access(
                &receiver.ty,
                &idx,
                &ctx.bounds_scope,
                &mut ctx.errors,
                expr.span,
            );
            HirLValue::Index {
                receiver: Box::new(receiver),
                idx: Box::new(idx),
            }
        }
        ExpressionKind::Dereference(inner) => {
            let inner_hir = convert_expression(ctx, inner);
            HirLValue::Deref(Box::new(inner_hir))
        }
        _ => {
            ctx.err(SemanticError::invalid_assignment_target(expr.span));
            HirLValue::Error
        }
    }
}

/// `true` when `expr` ultimately refers to an addressable storage
/// slot (a Local / Param / This / Global / Deref result, or a
/// projection through Field / Index of one of those). False for
/// by-value temporaries (literals, calls, arithmetic, casts, …)
/// whose codegen path would spill into a throwaway alloca.
fn has_addressable_root(expr: &HirExpr) -> bool {
    match &expr.kind {
        HirExprKind::Local(_)
        | HirExprKind::Param(_)
        | HirExprKind::Global(_)
        | HirExprKind::This
        | HirExprKind::Deref(_)
        | HirExprKind::ScopedPath { .. } => true,
        HirExprKind::Field(f) | HirExprKind::SafeField(f) => has_addressable_root(&f.receiver),
        HirExprKind::Index(i) => has_addressable_root(&i.receiver),
        _ => false,
    }
}

fn try_self_field_lvalue(ctx: &mut LowerCtx, name: &str, span: Span) -> Option<HirLValue> {
    let r = self_field_ref(ctx, name, span)?;
    Some(HirLValue::Field {
        receiver: Box::new(r.receiver),
        index: r.index,
        origin: r.class_id,
    })
}

#[cfg(test)]
mod tests {
    use super::super::super::scope::Symbol;
    use super::*;
    use axle_ast::expression::{Expression, ExpressionKind};
    use axle_common::NodeId;
    use axle_diagnostics::Span;
    use axle_hir::{HirType, LocalId, ParamId};

    fn sp() -> Span {
        Span::new(0, 1)
    }

    #[test]
    fn identifier_local_becomes_local_lvalue() {
        let mut ctx = LowerCtx::new();
        ctx.scope.declare(
            "x".into(),
            Symbol {
                kind: SymbolKind::Local(LocalId::new(5)),
                ty: HirType::I32,
                mutability: axle_ast::Mutability::Mutable,
            },
        );
        let e = Expression::new(ExpressionKind::Identifier("x".into()), sp(), NodeId::new(0));
        let lv = convert(&mut ctx, &e);
        assert!(matches!(lv, HirLValue::Local(id) if id.0 == 5));
    }

    #[test]
    fn identifier_param_becomes_param_lvalue() {
        let mut ctx = LowerCtx::new();
        ctx.scope.declare(
            "p".into(),
            Symbol {
                kind: SymbolKind::Param(ParamId::new(2)),
                ty: HirType::Bool,
                mutability: axle_ast::Mutability::Mutable,
            },
        );
        let e = Expression::new(ExpressionKind::Identifier("p".into()), sp(), NodeId::new(0));
        let lv = convert(&mut ctx, &e);
        assert!(matches!(lv, HirLValue::Param(id) if id.0 == 2));
    }

    #[test]
    fn undefined_identifier_errors_and_returns_error_lvalue() {
        let mut ctx = LowerCtx::new();
        let e = Expression::new(
            ExpressionKind::Identifier("ghost".into()),
            sp(),
            NodeId::new(0),
        );
        let lv = convert(&mut ctx, &e);
        assert!(matches!(lv, HirLValue::Error));
        assert_eq!(ctx.errors.len(), 1);
    }

    #[test]
    fn literal_is_not_a_valid_lvalue() {
        let mut ctx = LowerCtx::new();
        let e = Expression::new(ExpressionKind::IntLiteral(1), sp(), NodeId::new(0));
        let _ = convert(&mut ctx, &e);
        assert_eq!(ctx.errors.len(), 1);
    }
}
