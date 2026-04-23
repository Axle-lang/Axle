//! Convert an AST expression used as an assignment target into a
//! [`HirLValue`].
//!
//! The HIR restricts the shapes allowed on the left of `=` / `+=`:
//! locals, parameters, field accesses, index accesses, and
//! dereferences. An AST expression that doesn't match these forms
//! pushes a diagnostic and returns `HirLValue::Error` — no sentinel
//! `TypeId(0)` or `LocalId(0)` flows into codegen (C-06).

use super::super::ctx::SemaCtx;
use super::super::scope::SymbolKind;
use super::access::self_field_ref;
use super::convert_expression;
use crate::error::{ErrorCode, SemanticError};
use axle_ast::{Expression as AstExpression, ExpressionKind, Mutability};
use axle_common::Span;
use axle_hir::HirLValue;

pub fn convert(ctx: &mut SemaCtx, expr: &AstExpression) -> HirLValue {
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
                    ctx.err(SemanticError::new(
                        ErrorCode::E0004,
                        format!("Cannot assign to immutable variable '{}'", name),
                        expr.span,
                    ));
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
            let origin = super::access::receiver_type_id(&receiver.ty);
            match origin.and_then(|id| super::access::lookup_field(ctx, id, field)) {
                Some((index, _ty)) => HirLValue::Field {
                    receiver: Box::new(receiver),
                    index,
                    origin: origin.unwrap(),
                },
                None => {
                    let type_desc = origin.map_or_else(
                        || "(non-object type)".to_string(),
                        |id| {
                            ctx.type_name(id)
                                .map(|s| s.to_string())
                                .unwrap_or_else(|| format!("TypeId({})", id.0))
                        },
                    );
                    ctx.err(SemanticError::field_not_found(&type_desc, field, expr.span));
                    HirLValue::Error
                }
            }
        }
        ExpressionKind::IndexAccess { object, index } => {
            let receiver = convert_expression(ctx, object);
            let idx = convert_expression(ctx, index);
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
            ctx.err(SemanticError::new(
                crate::error::ErrorCode::E0001,
                "invalid assignment target",
                expr.span,
            ));
            HirLValue::Error
        }
    }
}

fn try_self_field_lvalue(ctx: &mut SemaCtx, name: &str, span: Span) -> Option<HirLValue> {
    let r = self_field_ref(ctx, name, span)?;
    Some(HirLValue::Field {
        receiver: Box::new(r.receiver),
        index: r.index,
        origin: r.class_id,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::super::scope::Symbol;
    use axle_ast::expression::{Expression, ExpressionKind};
    use axle_common::{NodeId, Span};
    use axle_hir::{HirType, LocalId, ParamId};

    fn sp() -> Span {
        Span::new(0, 1)
    }

    #[test]
    fn identifier_local_becomes_local_lvalue() {
        let mut ctx = SemaCtx::new();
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
        let mut ctx = SemaCtx::new();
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
        let mut ctx = SemaCtx::new();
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
        let mut ctx = SemaCtx::new();
        let e = Expression::new(ExpressionKind::IntLiteral(1), sp(), NodeId::new(0));
        let _ = convert(&mut ctx, &e);
        assert_eq!(ctx.errors.len(), 1);
    }
}
