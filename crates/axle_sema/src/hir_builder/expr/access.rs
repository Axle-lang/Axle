//! Member access and concurrency: `obj.field`, `obj?.field`,
//! `future.await(timeout)`, `spawn f(...)`.
//!
//! `FieldAccess` lowers to `HirExprKind::Field` when the field is
//! found in `ctx.naming.field_layouts`; unknown fields emit a diagnostic and
//! return `HirExpr::Error` (no sentinel `TypeId(0)` — C-06).
//! `SafeFieldAccess` (the `?.` operator) has no dedicated HIR
//! variant; it shares the same `Field` lowering for now. A later
//! pass will desugar the null check properly.
//!
//! Coherence P-05 / F-05 moved `spawn` here from `pointer_ops.rs`
//! so it lives next to its sibling `await_expr` — the two are
//! the two halves of the same concurrency expression surface.

use super::super::ctx::SemaCtx;
use super::convert_expression;
use crate::error::SemanticError;
use axle_ast::Expression as AstExpression;
use axle_ast::ExpressionKind as AstKind;
use axle_common::Span;
use axle_hir::{HirAwait, HirExpr, HirExprKind, HirFieldExpr, HirType, TypeId};

pub fn field_access(
    ctx: &mut SemaCtx,
    object: &AstExpression,
    field: &str,
    span: Span,
) -> HirExpr {
    let receiver = convert_expression(ctx, object);
    let origin = receiver_type_id(&receiver.ty);
    // If the field isn't found on the receiver type, emit a diagnostic
    // and return an error node immediately — no Field node with a
    // sentinel TypeId(0) that would silently reach codegen (C-06).
    let (index, ty, class_id) = match origin.and_then(|id| lookup_field(ctx, id, field)) {
        Some((idx, ty)) => {
            // origin is guaranteed Some here since lookup_field requires it.
            (idx, ty, origin.unwrap())
        }
        None => {
            let type_desc = origin.map_or_else(
                || "(non-object type)".to_string(),
                |id| ctx.pretty_type_id(id),
            );
            ctx.err(SemanticError::field_not_found(&type_desc, field, span));
            return ctx.make_error(span, HirType::Unit);
        }
    };

    // S.12b — audit §12.3 visibility enforcement. The field is
    // reachable if either: public, we're inside the stdlib, or the
    // owning type was declared in the current compile unit (which
    // in today's single-file sema means `ctx.naming.types_by_name`
    // contains its id). The last clause will become
    // `field.owner_module == ctx.current_module` once sema tracks
    // multi-module state (post-S.9).
    if let Some(entry) = ctx.naming
        .field_layouts
        .get(&class_id)
        .and_then(|layout| layout.iter().find(|e| e.name == field))
    {
        if !is_field_visible_here(ctx, class_id, entry.visibility) {
            ctx.err(crate::error::SemanticError::new(
                crate::error::ErrorCode::E0004,
                format!(
                    "Cannot access field `{}` — it is `{:?}` and \
                     its owning class was not declared in this module.",
                    field, entry.visibility
                ),
                span,
            ));
        }
    }

    ctx.make_expr(span, ty, HirExprKind::Field(HirFieldExpr {
        receiver: Box::new(receiver),
        index,
        origin: class_id,
    }))
}

/// `obj?.field` — null-guarded read. Audit C3 / BUG-SEMA-11. Shares
/// the same field-lookup machinery as [`field_access`], but emits
/// [`HirExprKind::SafeField`] so codegen can insert the explicit
/// null guard (returning `null` when the receiver is `null` instead
/// of dereferencing). The result type is wrapped in `Nullable<T>`
/// so the caller can chain further `?.` reads.
pub fn safe_field_access(
    ctx: &mut SemaCtx,
    object: &AstExpression,
    field: &str,
    span: Span,
) -> HirExpr {
    let receiver = convert_expression(ctx, object);
    let origin = receiver_type_id(&receiver.ty);
    let (index, base_ty, class_id) = match origin.and_then(|id| lookup_field(ctx, id, field)) {
        Some((idx, ty)) => (idx, ty, origin.unwrap()),
        None => {
            let type_desc = origin.map_or_else(
                || "(non-object type)".to_string(),
                |id| ctx.pretty_type_id(id),
            );
            ctx.err(SemanticError::field_not_found(&type_desc, field, span));
            return ctx.make_error(span, HirType::Unit);
        }
    };
    // `?.` returns `Nullable<T>` — the receiver may be null, in which
    // case the result is null; otherwise the field load runs normally.
    let ty = match base_ty {
        HirType::Nullable(_) => base_ty,
        other => HirType::Nullable(Box::new(other)),
    };
    ctx.make_expr(span, ty, HirExprKind::SafeField(HirFieldExpr {
        receiver: Box::new(receiver),
        index,
        origin: class_id,
    }))
}

/// Audit §12.3 access rule. Today "same module" collapses to
/// "declared in the current compile unit" since sema is
/// single-file; when `ctx.current_module` lands (S.9 follow-up)
/// this turns into a real cross-module check.
fn is_field_visible_here(
    ctx: &SemaCtx,
    owner: TypeId,
    visibility: axle_ast::Visibility,
) -> bool {
    match visibility {
        axle_ast::Visibility::Public => true,
        axle_ast::Visibility::Private | axle_ast::Visibility::Protected => {
            if ctx.is_stdlib_module {
                return true;
            }
            // Locally-declared classes keep their field ids
            // registered in `types_by_name`. A hit there means the
            // user's own class — private access allowed.
            ctx.naming.types_by_name.values().any(|id| *id == owner)
        }
    }
}

/// Peel any pointer wrapping and return the underlying user-type id,
/// if any. `None` for primitives / arrays / tuples / etc. — a
/// field access there is a genuine type error (caught by the legacy
/// passes).
pub(super) fn receiver_type_id(ty: &HirType) -> Option<TypeId> {
    match ty {
        HirType::User(id) => Some(*id),
        HirType::HeapOwned(inner)
        | HirType::HeapShared(inner)
        | HirType::Borrow(inner) => receiver_type_id(inner),
        HirType::ArenaRef(inner, _) => receiver_type_id(inner),
        HirType::Nullable(inner) => receiver_type_id(inner),
        _ => None,
    }
}

pub(super) fn lookup_field(
    ctx: &SemaCtx,
    id: TypeId,
    name: &str,
) -> Option<(u32, HirType)> {
    let layout = ctx.naming.field_layouts.get(&id)?;
    layout
        .iter()
        .enumerate()
        .find(|(_, e)| e.name == name)
        .map(|(idx, e)| (idx as u32, e.ty.clone()))
}

/// Resolved form of `ctx.current_class.<name>` — the building
/// blocks that both `identifier::check` (rvalue) and
/// `lvalue::convert` (lvalue) need to rewrite a bare name into an
/// implicit `self.field` reference. Factored here so the two call
/// sites don't duplicate the field lookup + self-receiver synthesis.
pub(super) struct SelfFieldRef {
    pub class_id: TypeId,
    pub index: u32,
    pub field_ty: HirType,
    pub receiver: HirExpr,
}

/// If `ctx.current_class` is set and the enclosing class declares a
/// field named `name`, return everything a caller needs to build an
/// implicit `self.field` access. Uses `ctx.current_self_param` — set by
/// `function::convert_method` — so the `self` receiver is never hardcoded
/// as `ParamId(0)`.
pub(super) fn self_field_ref(
    ctx: &mut SemaCtx,
    name: &str,
    span: Span,
) -> Option<SelfFieldRef> {
    let class_id = ctx.current_class?;
    let self_id = ctx.current_self_param?;
    let (index, field_ty) = lookup_field(ctx, class_id, name)?;
    let self_ty = HirType::HeapOwned(Box::new(HirType::User(class_id)));
    let receiver = ctx.make_expr(span, self_ty, HirExprKind::Param(self_id));
    Some(SelfFieldRef {
        class_id,
        index,
        field_ty,
        receiver,
    })
}

pub fn await_expr(
    ctx: &mut SemaCtx,
    future: &AstExpression,
    timeout: Option<&AstExpression>,
    span: Span,
) -> HirExpr {
    let fut = convert_expression(ctx, future);
    // If we can see through a `Future<T>` / `AsyncFuture<T>`, the
    // awaited value has type `T`. Otherwise fall back to Unit.
    let ty = match &fut.ty {
        HirType::Future(inner) | HirType::AsyncFuture(inner) => (**inner).clone(),
        _ => HirType::Unit,
    };
    let timeout_hir = timeout.map(|t| Box::new(convert_expression(ctx, t)));
    ctx.make_expr(span, ty, HirExprKind::Await(HirAwait {
        future: Box::new(fut),
        timeout: timeout_hir,
    }))
}

/// `spawn e` — schedule `e` on a worker thread and return a
/// `Future<T>` for the eventual result. Sibling of [`await_expr`].
///
/// Audit D5 / BUG-SEMA-10: `spawn e` only makes sense when `e` is
/// a call expression — `spawn 42` has no thread target. Diagnose
/// eagerly here rather than letting codegen's `concurrency.rs`
/// surface a later `Unsupported`.
pub fn spawn(ctx: &mut SemaCtx, operand: &AstExpression, span: Span) -> HirExpr {
    if !matches!(operand.kind, AstKind::FunctionCall { .. } | AstKind::MethodCall { .. }) {
        ctx.err(SemanticError::type_mismatch(
            "`spawn` requires a function or method call expression",
            span,
        ));
    }
    let inner = convert_expression(ctx, operand);
    let ty = HirType::Future(Box::new(inner.ty.clone()));
    ctx.make_expr(span, ty, HirExprKind::Spawn(Box::new(inner)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::pointer_ops;
    use axle_ast::{Expression, ExpressionKind, NodeId};

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn int(v: i64) -> Expression {
        Expression::new(ExpressionKind::IntLiteral(v), sp(), NodeId::new(0))
    }

    #[test]
    fn field_access_without_layout_emits_error_and_returns_error_node() {
        // Receiver is an i32 literal — no user type, no layout.
        // Now returns HirExpr::Error (not a Field node with sentinel ids).
        let mut ctx = SemaCtx::new();
        let obj = int(1);
        let e = field_access(&mut ctx, &obj, "x", sp());
        assert!(matches!(e.kind, HirExprKind::Error), "must return Error node");
        assert_eq!(ctx.errors.len(), 1, "field-not-found error must be emitted");
    }

    #[test]
    fn field_access_with_layout_resolves_index_and_type() {
        use super::super::super::ctx::FieldLayoutEntry;
        use axle_ast::{Expression, ExpressionKind, NodeId};
        let mut ctx = SemaCtx::new();
        let point_id = axle_hir::TypeId::new(3);
        ctx.naming.field_layouts.insert(
            point_id,
            vec![
                FieldLayoutEntry {
                    name: "x".into(),
                    ty: HirType::I32,
                    visibility: axle_ast::Visibility::Public,
                },
                FieldLayoutEntry {
                    name: "y".into(),
                    ty: HirType::I64,
                    visibility: axle_ast::Visibility::Public,
                },
            ],
        );
        // A receiver of type `User(3)` — we fake one with a cast
        // by directly building an expression.
        ctx.scope.declare(
            "p".into(),
            super::super::super::scope::Symbol {
                kind: super::super::super::scope::SymbolKind::Local(axle_hir::LocalId::new(0)),
                ty: HirType::User(point_id),
                mutability: axle_ast::Mutability::Mutable,
            },
        );
        let recv = Expression::new(
            ExpressionKind::Identifier("p".into()),
            sp(),
            NodeId::new(0),
        );
        let e = field_access(&mut ctx, &recv, "y", sp());
        assert_eq!(e.ty, HirType::I64);
        let HirExprKind::Field(f) = e.kind else {
            panic!();
        };
        assert_eq!(f.index, 1);
        assert_eq!(f.origin, point_id);
    }

    #[test]
    fn await_peels_future_type() {
        let mut ctx = SemaCtx::new();
        // Build `spawn 0` so the inner future has Future(I32).
        // (`spawn` emits a diagnostic because `0` isn't a call
        // expression — we only care about the HIR shape here.)
        let f = spawn(&mut ctx, &int(0), sp());
        assert_eq!(f.ty, HirType::Future(Box::new(HirType::I32)));
        // Directly construct an Await HIR from it.
        let ty = match &f.ty {
            HirType::Future(inner) | HirType::AsyncFuture(inner) => (**inner).clone(),
            _ => HirType::Unit,
        };
        assert_eq!(ty, HirType::I32);
    }

    /// Regression for BUG-SEMA-10 — `spawn 42` must diagnose.
    /// Moved here with the function (coherence P-05 / F-05).
    #[test]
    fn spawn_non_call_errors() {
        let mut ctx = SemaCtx::new();
        let _ = spawn(&mut ctx, &int(42), sp());
        assert!(!ctx.errors.is_empty());
    }

    #[test]
    fn await_without_future_type_defaults_to_unit() {
        let mut ctx = SemaCtx::new();
        let e = await_expr(&mut ctx, &int(0), None, sp());
        assert_eq!(e.ty, HirType::Unit);
    }
}
