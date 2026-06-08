//! Convert an AST expression used as an assignment target into a
//! [`HirLValue`].
//!
//! The HIR restricts the shapes allowed on the left of `=` / `+=`:
//! locals, parameters, field accesses, index accesses, and
//! dereferences. An AST expression that doesn't match these forms
//! pushes a diagnostic and returns `HirLValue::Error` — no sentinel
//! `TypeId(0)` or `LocalId(0)` flows into codegen.

use super::access;
use super::access::self_field_ref;
use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr::convert_expression;
use crate::hir_builder::scope::SymbolKind;
use axle_ast::{Expression as AstExpression, ExpressionKind, Mutability};
use axle_diagnostics::Span;
use axle_hir::{HirExpr, HirExprKind, HirLValue, TypeId};

pub(crate) fn convert(ctx: &mut LowerCtx, expr: &AstExpression) -> HirLValue {
    match &expr.kind {
        ExpressionKind::Identifier(name) => match ctx.fn_ctx.scope.lookup(name).cloned() {
            Some(sym) => {
                // Reject writes through a `const` binding. Assignment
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
            check_const_root(ctx, &receiver, expr.span);
            let receiver_is_this = matches!(receiver.kind, HirExprKind::This);
            let origin = receiver.ty.peel_class_id();
            // Destructure `origin` first so the success arm holds the
            // id directly — no `unwrap` whose invariant is "origin was
            // Some when lookup_field returned Some".
            match origin {
                Some(id) => match access::lookup_field(ctx, id, field) {
                    Some((index, _ty)) => {
                        enforce_field_writable(ctx, id, index, receiver_is_this, field, expr.span);
                        HirLValue::Field {
                            receiver: Box::new(receiver),
                            index,
                            origin: id,
                        }
                    }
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
            // `arr[i] = …` is rejected for the same provable cases and
            // carries the same bounds-guard policy for codegen.
            let check = crate::hir_builder::bounds::check_index_access(
                &receiver.ty,
                &idx,
                &ctx.fn_ctx.bounds_scope,
                &mut ctx.errors,
                expr.span,
            );
            check_const_root(ctx, &receiver, expr.span);
            HirLValue::Index {
                receiver: Box::new(receiver),
                idx: Box::new(idx),
                idx_signedness: axle_hir::IndexSignedness::default(),
                check,
            }
        }
        ExpressionKind::Dereference(inner) => {
            let inner_hir = convert_expression(ctx, inner);
            // Writing through a raw `ptr<T>` is an unchecked store —
            // only legal inside `unsafe` (mirror of the read gate in
            // `pointer_ops::dereference`).
            if matches!(inner_hir.ty, axle_hir::HirType::Ptr(_)) && !ctx.in_unsafe() {
                ctx.err(SemanticError::raw_ptr_op_outside_unsafe(
                    "writing through a `ptr<T>`",
                    expr.span,
                ));
            }
            check_const_root(ctx, &inner_hir, expr.span);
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

/// Walk projections (Field / SafeField / Index / Deref) to the root
/// binding and emit `immutable_assignment` if that root is `Const`.
/// Mirrors the check the bare `Identifier` path applies — without
/// it, `MY_CONST.field = …`, `MY_CONST[0] = …`, and `*MY_CONST = …`
/// were silently accepted while `MY_CONST = …` was rejected.
///
/// A `Mutable` root is accepted; only a `Const` root is rejected here
/// — re-binding `const x` is the error, not mutation through a mutable
/// binding. (`readonly` is a field-level rule, enforced separately in
/// `enforce_field_writable`.)
fn check_const_root(ctx: &mut LowerCtx, expr: &HirExpr, span: Span) {
    let const_name = const_root_name(ctx, expr);
    if let Some(name) = const_name {
        ctx.err(SemanticError::immutable_assignment(&name, span));
    }
}

/// If `expr` projects through Field / SafeField / Index / Deref to a
/// `Const` Local / Param root, return that binding's name (for the
/// diagnostic). `None` means either no const root, or no root at all
/// (temporary / call result — those are filtered earlier by
/// `has_addressable_root` for Field, and meaningless to const-check
/// for Index / Deref since codegen already errors).
fn const_root_name(ctx: &LowerCtx, expr: &HirExpr) -> Option<String> {
    match &expr.kind {
        HirExprKind::Local(id) => match ctx.fn_ctx.scope.mutability_of_local(*id)? {
            Mutability::Const => Some(name_of_local(ctx, *id).unwrap_or_else(|| "<local>".into())),
            _ => None,
        },
        HirExprKind::Param(id) => match ctx.fn_ctx.scope.mutability_of_param(*id)? {
            Mutability::Const => Some(name_of_param(ctx, *id).unwrap_or_else(|| "<param>".into())),
            _ => None,
        },
        HirExprKind::Field(f) | HirExprKind::SafeField(f) => const_root_name(ctx, &f.receiver),
        HirExprKind::Index(i) => const_root_name(ctx, &i.receiver),
        HirExprKind::Deref(inner) => const_root_name(ctx, inner),
        _ => None,
    }
}

/// Reverse-lookup a local's source name by walking the scope frames.
/// Linear in the number of in-scope bindings — only called on the
/// error path, so the cost doesn't matter.
fn name_of_local(ctx: &LowerCtx, id: axle_hir::LocalId) -> Option<String> {
    ctx.fn_ctx.scope.find_local_name(id)
}

fn name_of_param(ctx: &LowerCtx, id: axle_hir::ParamId) -> Option<String> {
    ctx.fn_ctx.scope.find_param_name(id)
}

/// Reject a write to a `readonly` field outside its class's
/// constructor. A `readonly` field is assignable only on `this` inside
/// the owning class's ctor (`receiver_is_this && current_ctor_class ==
/// Some(origin)`); any other write is E0004.
fn enforce_field_writable(
    ctx: &mut LowerCtx,
    origin: TypeId,
    index: u32,
    receiver_is_this: bool,
    field: &str,
    span: Span,
) {
    if access::field_is_readonly(ctx, origin, index)
        && !(receiver_is_this && ctx.fn_ctx.current_ctor_class == Some(origin))
    {
        let class = ctx.pretty_type_id(origin);
        ctx.err(SemanticError::readonly_field_write(field, &class, span));
    }
}

fn try_self_field_lvalue(ctx: &mut LowerCtx, name: &str, span: Span) -> Option<HirLValue> {
    let r = self_field_ref(ctx, name, span)?;
    enforce_field_writable(ctx, r.class_id, r.index, true, name, span);
    Some(HirLValue::Field {
        receiver: Box::new(r.receiver),
        index: r.index,
        origin: r.class_id,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hir_builder::scope::Symbol;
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
        ctx.fn_ctx.scope.declare(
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
        ctx.fn_ctx.scope.declare(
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

    #[test]
    fn index_through_const_root_emits_immutable_assignment() {
        // `let const arr : i32[] = …; arr[0] = 9;` — the bare
        // identifier path already rejects `arr = …`; the projection
        // path must reject `arr[0] = …` for the same reason.
        let mut ctx = LowerCtx::new();
        ctx.fn_ctx.scope.declare(
            "arr".into(),
            Symbol {
                kind: SymbolKind::Local(LocalId::new(7)),
                ty: HirType::Array {
                    elem: Box::new(HirType::I32),
                    size: axle_hir::ArraySize::Static(3),
                },
                mutability: axle_ast::Mutability::Const,
            },
        );
        let e = Expression::new(
            ExpressionKind::IndexAccess {
                object: Box::new(Expression::new(
                    ExpressionKind::Identifier("arr".into()),
                    sp(),
                    NodeId::new(0),
                )),
                index: Box::new(Expression::new(
                    ExpressionKind::IntLiteral(0),
                    sp(),
                    NodeId::new(0),
                )),
            },
            sp(),
            NodeId::new(0),
        );
        let _ = convert(&mut ctx, &e);
        assert!(
            ctx.errors
                .iter()
                .any(|d| d.code == crate::error::ErrorCode::E0004),
            "expected E0004 (immutable assignment) on arr[0] = … through const root, got {:?}",
            ctx.errors
        );
    }

    #[test]
    fn deref_through_const_root_emits_immutable_assignment() {
        // `let const p : *i32 = …; *p = 1;` — same logic as above.
        let mut ctx = LowerCtx::new();
        ctx.fn_ctx.scope.declare(
            "p".into(),
            Symbol {
                kind: SymbolKind::Local(LocalId::new(3)),
                ty: HirType::HeapOwned(Box::new(HirType::I32)),
                mutability: axle_ast::Mutability::Const,
            },
        );
        let e = Expression::new(
            ExpressionKind::Dereference(Box::new(Expression::new(
                ExpressionKind::Identifier("p".into()),
                sp(),
                NodeId::new(0),
            ))),
            sp(),
            NodeId::new(0),
        );
        let _ = convert(&mut ctx, &e);
        assert!(
            ctx.errors
                .iter()
                .any(|d| d.code == crate::error::ErrorCode::E0004),
            "expected E0004 on *p = … through const root, got {:?}",
            ctx.errors
        );
    }
}
