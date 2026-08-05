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
use axle_hir::{HirExpr, HirExprKind, HirLValue, HirType, TypeId};

pub(crate) fn convert(ctx: &mut LowerCtx, expr: &AstExpression) -> HirLValue {
    match &expr.kind {
        ExpressionKind::Identifier(name) => identifier_lvalue(ctx, name, expr.span),
        ExpressionKind::FieldAccess { object, field } => {
            field_access_lvalue(ctx, object, field, expr.span)
        }
        ExpressionKind::IndexAccess { object, index } => {
            index_access_lvalue(ctx, object, index, expr.span)
        }
        ExpressionKind::Dereference(inner) => deref_lvalue(ctx, inner, expr.span),
        _ => {
            ctx.err(SemanticError::invalid_assignment_target(expr.span));
            HirLValue::Error
        }
    }
}

/// Resolve a bare-name assignment target to a Local / Param lvalue,
/// falling back to an implicit `self.field` write inside a class method.
fn identifier_lvalue(ctx: &mut LowerCtx, name: &str, span: Span) -> HirLValue {
    let Some(sym) = ctx.fn_ctx.scope.lookup(name).cloned() else {
        // A bare name that isn't a local/param may still be an
        // implicit `self.field` write (mirror of the rvalue fallback
        // in `identifier::check`).
        if let Some(lv) = try_self_field_lvalue(ctx, name, span) {
            return lv;
        }
        ctx.err(SemanticError::undefined_variable(name, span));
        return HirLValue::Error;
    };
    // Reject writes through a `const` binding (`x = v`, `x += v`,
    // `x++`) — E0004. Method-param mutability is driven by
    // `OwnershipKind`: only `mut<T>` makes it Mutable; the rest
    // (Borrowed / Owned / Shared) → Const.
    if matches!(sym.mutability, Mutability::Const) {
        ctx.err(SemanticError::immutable_assignment(name, span));
    }
    match sym.kind {
        SymbolKind::Local(id) => HirLValue::Local(id),
        SymbolKind::Param(id) => HirLValue::Param(id),
    }
}

fn field_access_lvalue(
    ctx: &mut LowerCtx,
    object: &AstExpression,
    field: &str,
    span: Span,
) -> HirLValue {
    let receiver = convert_expression(ctx, object);
    // A field write through a raw `ptr<T>` is unchecked pointer
    // arithmetic of the same class as a deref store — only legal
    // inside `unsafe` (mirror of `deref_lvalue` and the cast gate).
    // Diagnosing here also replaces the misleading "non-object type"
    // message the `peel_class_id` miss below would otherwise produce.
    if matches!(receiver.ty, HirType::Ptr(_)) && !ctx.in_unsafe() {
        ctx.err(SemanticError::raw_ptr_op_outside_unsafe(
            "accessing a field through a `ptr<T>`",
            span,
        ));
        return HirLValue::Error;
    }
    // Reject `<temporary>.field = …` where the receiver is a by-value
    // expression with no backing storage (struct literal, call
    // result, …). Codegen would spill the value into a fresh alloca
    // and the write would be discarded at end of function — silent
    // data loss. Pointer wrappers and rooted lvalues (Local / Param /
    // This / Field / Index / Deref / Global) keep working.
    if !receiver.ty.is_pointer_like() && !has_addressable_root(&receiver) {
        ctx.err(SemanticError::cannot_mutate_temporary_field(span));
        return HirLValue::Error;
    }
    check_const_root(ctx, &receiver, span);
    let receiver_is_self = matches!(receiver.kind, HirExprKind::SelfExpr);
    let Some(id) = receiver.ty.peel_class_id() else {
        ctx.err(SemanticError::field_not_found(
            access::NON_OBJECT_TYPE_LABEL,
            field,
            span,
        ));
        return HirLValue::Error;
    };
    let Some((index, _ty)) = access::lookup_field(ctx, id, field) else {
        ctx.err(SemanticError::field_not_found(
            &ctx.pretty_type_id(id),
            field,
            span,
        ));
        return HirLValue::Error;
    };
    // A write to a private/protected field is gated by the same unit-level
    // visibility rule as a read (`enforce_field_visibility`): user code cannot
    // store to a stdlib container's private `cap`/`mask` (a reproduced OOB
    // otherwise). Soundness of a *user*-class invariant against a same-unit
    // sibling write is enforced structurally in the relational engine, which
    // drops any invariant whose fields are written from outside the class —
    // rather than tightening the language surface (fields are private by
    // default and are legitimately written cross-object).
    access::enforce_field_visibility(ctx, id, field, span);
    enforce_field_writable(ctx, id, index, receiver_is_self, field, span);
    HirLValue::Field {
        receiver: Box::new(receiver),
        index,
        origin: id,
    }
}

fn index_access_lvalue(
    ctx: &mut LowerCtx,
    object: &AstExpression,
    index: &AstExpression,
    span: Span,
) -> HirLValue {
    let receiver = convert_expression(ctx, object);
    // Indexing through a raw `ptr<T>` is unchecked pointer arithmetic —
    // only legal inside `unsafe` (mirror of `deref_lvalue` and
    // `field_access_lvalue`).
    if matches!(receiver.ty, HirType::Ptr(_)) && !ctx.in_unsafe() {
        ctx.err(SemanticError::raw_ptr_op_outside_unsafe(
            "indexing a `ptr<T>`",
            span,
        ));
        return HirLValue::Error;
    }
    let idx = convert_expression(ctx, index);
    // Mirror the rvalue integer-index guard on the write path so
    // `arr[i] = …` stamps the same "a GEP index is an integer"
    // invariant codegen relies on.
    access::require_integer_index(ctx, &idx, span);
    // Mirror the rvalue bounds check on the write path so `arr[i] = …`
    // is rejected for the same provable cases and carries the same
    // bounds-guard policy for codegen.
    let bounds = crate::hir_builder::bounds::check_index_access(
        &receiver,
        &idx,
        &ctx.fn_ctx.bounds_scope,
        &mut ctx.errors,
        span,
    );
    check_const_root(ctx, &receiver, span);
    HirLValue::Index {
        receiver: Box::new(receiver),
        idx: Box::new(idx),
        idx_signedness: axle_hir::IndexSignedness::default(),
        check: bounds.check,
        len_source: bounds.len_source,
    }
}

fn deref_lvalue(ctx: &mut LowerCtx, inner: &AstExpression, span: Span) -> HirLValue {
    let inner_hir = convert_expression(ctx, inner);
    // Writing through a raw `ptr<T>` is an unchecked store — only legal
    // inside `unsafe` (mirror of the read gate in
    // `pointer_ops::dereference`).
    if matches!(inner_hir.ty, HirType::Ptr(_)) && !ctx.in_unsafe() {
        ctx.err(SemanticError::raw_ptr_op_outside_unsafe(
            "writing through a `ptr<T>`",
            span,
        ));
    }
    // Symmetry with `pointer_ops::dereference`: a non-dereferenceable
    // operand must diagnose, never produce a `Deref` that codegen
    // would hand to `into_pointer_value()` (an inkwell panic, not a
    // typed error). `Unit` / `Error` are post-error sentinels and skip
    // the cascade — the operand already failed upstream.
    if inner_hir.ty.peel_pointer().is_none()
        && !matches!(inner_hir.ty, HirType::Unit | HirType::Error)
    {
        let p = ctx.pretty_type(&inner_hir.ty);
        ctx.err(SemanticError::deref_non_pointer(&p, span));
        return HirLValue::Error;
    }
    check_const_root(ctx, &inner_hir, span);
    HirLValue::Deref(Box::new(inner_hir))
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
        | HirExprKind::SelfExpr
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
/// constructor. A `readonly` field is assignable only on `self` inside
/// the owning class's ctor (`receiver_is_self && current_ctor_class ==
/// Some(origin)`); any other write is E0004.
fn enforce_field_writable(
    ctx: &mut LowerCtx,
    origin: TypeId,
    index: u32,
    receiver_is_self: bool,
    field: &str,
    span: Span,
) {
    if access::field_is_readonly(ctx, origin, index)
        && !(receiver_is_self && ctx.fn_ctx.current_ctor_class == Some(origin))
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

    /// S1 regression: `*<non-pointer> = …` must diagnose and return
    /// `HirLValue::Error`, never a `Deref` that codegen would hand to
    /// `into_pointer_value()` (an inkwell panic). Mirror of the rvalue
    /// `deref_non_pointer` gate.
    #[test]
    fn test_deref_lvalue_non_pointer_emits_error_and_error_lvalue() {
        let mut ctx = LowerCtx::new();
        // `*42 = …` — the operand `42` is an `i32`, not a pointer.
        let e = Expression::new(
            ExpressionKind::Dereference(Box::new(Expression::new(
                ExpressionKind::IntLiteral(42),
                sp(),
                NodeId::new(0),
            ))),
            sp(),
            NodeId::new(0),
        );
        let lv = convert(&mut ctx, &e);
        assert!(matches!(lv, HirLValue::Error));
        assert!(
            ctx.errors
                .iter()
                .any(|d| d.code == crate::error::ErrorCode::E0001),
            "expected E0001 (deref non-pointer) on *42 = …, got {:?}",
            ctx.errors
        );
    }

    /// S2 regression: the write path `arr[<non-integer>] = …` must
    /// stamp the same integer-index invariant as the read path.
    #[test]
    fn test_index_lvalue_non_integer_index_emits_error() {
        let mut ctx = LowerCtx::new();
        ctx.fn_ctx.scope.declare(
            "arr".into(),
            Symbol {
                kind: SymbolKind::Local(LocalId::new(1)),
                ty: HirType::Array {
                    elem: Box::new(HirType::I32),
                    size: axle_hir::ArraySize::Static(3),
                },
                mutability: axle_ast::Mutability::Mutable,
            },
        );
        // `arr[true] = …`
        let e = Expression::new(
            ExpressionKind::IndexAccess {
                object: Box::new(Expression::new(
                    ExpressionKind::Identifier("arr".into()),
                    sp(),
                    NodeId::new(0),
                )),
                index: Box::new(Expression::new(
                    ExpressionKind::BoolLiteral(true),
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
                .any(|d| d.code == crate::error::ErrorCode::E0001),
            "expected E0001 (index not integer) on arr[true] = …, got {:?}",
            ctx.errors
        );
    }

    /// S3 regression: a field write through a raw `ptr<T>` outside
    /// `unsafe` is E0707 (and `HirLValue::Error`), not a misleading
    /// "non-object type" field-not-found.
    #[test]
    fn test_field_lvalue_through_raw_ptr_outside_unsafe_is_e0707() {
        let mut ctx = LowerCtx::new();
        ctx.fn_ctx.scope.declare(
            "p".into(),
            Symbol {
                kind: SymbolKind::Local(LocalId::new(2)),
                ty: HirType::Ptr(Some(Box::new(HirType::I32))),
                mutability: axle_ast::Mutability::Mutable,
            },
        );
        let e = Expression::new(
            ExpressionKind::FieldAccess {
                object: Box::new(Expression::new(
                    ExpressionKind::Identifier("p".into()),
                    sp(),
                    NodeId::new(0),
                )),
                field: "x".into(),
            },
            sp(),
            NodeId::new(0),
        );
        let lv = convert(&mut ctx, &e);
        assert!(matches!(lv, HirLValue::Error));
        assert!(
            ctx.errors
                .iter()
                .any(|d| d.code == crate::error::ErrorCode::E0707),
            "expected E0707 on p.x = … through raw ptr, got {:?}",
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
