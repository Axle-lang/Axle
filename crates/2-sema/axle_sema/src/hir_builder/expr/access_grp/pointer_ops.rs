//! Pointer single-operand expressions:
//! `&x`, `*p`, plus the compiler-inserted `RefcountInc` /
//! `RefcountDec` wrappers.
//!
//! All of these recurse on a single operand and emit the matching
//! HIR variant. Their HIR types are derived structurally:
//!
//! - `&x` → `HeapOwned(inner)` (MVP; later refined to HeapShared /
//!   ArenaRef / Borrow by escape analysis).
//! - `*p` → the pointee type peeled one level.
//! - refcount ops preserve the operand type.
//!
//! `address_of` accepts any operand, place or not, because codegen's
//! `assignment::addr_of` has an answer for both: a place (`&x`,
//! `&arr[i]`, `&obj.f`, `&*p`) is addressed through the same resolver
//! the write path uses, so the pointer names the storage a store to
//! that place would reach; a by-value temporary (`&42`, `&(a + b)`)
//! owns no storage, so one is created for it in the entry block. No
//! `has_addressable_root` guard is needed here — taking the address of
//! a temporary is a supported construct, not a defect to reject at
//! lowering.

use axle_ast::Expression as AstExpression;
use axle_diagnostics::Span;
use axle_hir::{HirExpr, HirExprKind, HirType, PointerNullability};

use crate::error::SemanticError;
use crate::hir_builder::bounds::place_key_of;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr::convert_expression;

pub(crate) fn address_of(ctx: &mut LowerCtx, operand: &AstExpression, span: Span) -> HirExpr {
    let inner = convert_expression(ctx, operand);
    // `&x` hands out an opaque mutation channel: a later write through the
    // pointer can change `x` past any range/length proof this pass made.
    // Drop those facts so a subsequent `arr[x]` (or `x[i]`) keeps its
    // runtime guard — the lowering-time mirror of `range`'s address-of
    // poisoning.
    //
    // `place_key_of` names a **binding** (`Local` / `Param`) and nothing else,
    // so `&arr[i]` and `&obj.f` invalidate nothing. That is deliberate, and
    // it needs saying because those two now hand out the element's and the
    // field's real address rather than a copy's: what becomes writable is one
    // *element* or one *field*, and no fact reachable from here is stated
    // about either. The scope keys lengths on bindings; `range::eval` answers
    // `Interval::top()` for every `Index` read, so it holds no interval an
    // element write could falsify; and `bounds_dom`'s signature has no
    // element leaf (`Base` and `Idx` bottom out at `Local` / `Param` /
    // literal), which is the same reason its `target_invalidates` lets an
    // element store through.
    //
    // So the silence is sound on today's facts, not on principle. A fact
    // keyed on an element or a field value — an interval for `arr[i]`, a
    // length read out of a field — makes this a hole the moment it lands,
    // and closing it means giving `place_key_of` a key for that shape rather
    // than adding a case here.
    if let Some(key) = place_key_of(&inner) {
        ctx.fn_ctx.bounds_scope.invalidate_place(key);
    }
    let ty = HirType::HeapOwned(Box::new(inner.ty.clone()));
    ctx.make_expr(span, ty, HirExprKind::AddrOf(Box::new(inner)))
}

pub(crate) fn dereference(ctx: &mut LowerCtx, operand: &AstExpression, span: Span) -> HirExpr {
    let inner = convert_expression(ctx, operand);
    // Dereferencing a raw `ptr<T>` is an unchecked read — only legal
    // inside `unsafe`. Managed pointers (`T*`, `Shared<T>`) and the
    // compiler-inserted refcount wrappers carry no `HirType::Ptr` and
    // are not gated here.
    if matches!(inner.ty, HirType::Ptr(_)) && !ctx.in_unsafe() {
        ctx.err(SemanticError::raw_ptr_op_outside_unsafe(
            "dereferencing a `ptr<T>`",
            span,
        ));
    }
    // A non-pointer operand must diagnose rather than silently
    // re-using the operand type. Skip when the operand has already
    // errored upstream.
    let ty = match inner.ty.peel_pointer() {
        Some(inner_ty) => inner_ty.clone(),
        None => {
            if !matches!(inner.ty, HirType::Unit | HirType::Error) {
                let inner_p = ctx.pretty_type(&inner.ty);
                ctx.err(SemanticError::deref_non_pointer(&inner_p, span));
            }
            HirType::Error
        }
    };
    ctx.make_expr(span, ty, HirExprKind::Deref(Box::new(inner)))
}

pub(crate) fn refcount_inc(ctx: &mut LowerCtx, operand: &AstExpression, span: Span) -> HirExpr {
    let inner = convert_expression(ctx, operand);
    // Refcount ops require HeapShared<T> (the refcount header lives
    // on the shared-alloc side only).
    check_heap_shared(ctx, &inner.ty, span);
    let ty = inner.ty.clone();
    let class_id = ty.peel_class_id();
    ctx.make_expr(
        span,
        ty,
        HirExprKind::RefcountInc {
            nullability: Default::default(),
            class_id,
            inner: Box::new(inner),
            atomicity: Default::default(),
        },
    )
}

pub(crate) fn refcount_dec(ctx: &mut LowerCtx, operand: &AstExpression, span: Span) -> HirExpr {
    let inner = convert_expression(ctx, operand);
    check_heap_shared(ctx, &inner.ty, span);
    let ty = inner.ty.clone();
    let class_id = ty.peel_class_id();
    ctx.make_expr(
        span,
        ty,
        HirExprKind::RefcountDec {
            // Lowered before `local_nullability` has proved any binding, so a
            // bare local reads as `MaybeNull`: it may hold a zeroed slot.
            nullability: PointerNullability::of_operand_with(&inner, |_| None),
            class_id,
            inner: Box::new(inner),
            atomicity: Default::default(),
        },
    )
}

fn check_heap_shared(ctx: &mut LowerCtx, ty: &HirType, span: Span) {
    if matches!(ty, HirType::HeapShared(_) | HirType::Unit | HirType::Error) {
        return;
    }
    let ty_p = ctx.pretty_type(ty);
    ctx.err(SemanticError::refcount_non_shared(&ty_p, span));
}

#[cfg(test)]
mod tests {
    use axle_ast::{Expression, ExpressionKind, Mutability, NodeId};
    use axle_hir::LocalId;

    use super::*;
    use crate::error::ErrorCode;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn int(v: i128) -> Expression {
        Expression::new(ExpressionKind::IntLiteral(v), sp(), NodeId::new(0))
    }

    #[test]
    fn address_of_i32_is_heap_owned_i32() {
        let mut ctx = LowerCtx::new();
        let e = address_of(&mut ctx, &int(1), sp());
        assert_eq!(e.ty, HirType::HeapOwned(Box::new(HirType::I32)));
    }

    // CONV-033 error case: an `&<undefined>` operand errors upstream
    // (E0xxx for the unresolved name) and `address_of` still wraps it
    // into an `AddrOf` of the operand's `Error` type without panicking
    // — the diagnostic is the operand's, not a second one here.
    #[test]
    fn test_address_of_errored_operand_wraps_without_panic() {
        let mut ctx = LowerCtx::new();
        let ghost = Expression::new(
            ExpressionKind::Identifier("ghost".into()),
            sp(),
            NodeId::new(0),
        );
        let e = address_of(&mut ctx, &ghost, sp());
        assert!(matches!(e.kind, HirExprKind::AddrOf(_)));
        assert!(
            !ctx.errors.is_empty(),
            "the undefined operand must have produced a diagnostic"
        );
    }

    #[test]
    fn dereference_peels_one_level() {
        let mut ctx = LowerCtx::new();
        let addr = address_of(&mut ctx, &int(1), sp());
        let peeled = addr.ty.peel_pointer().cloned().unwrap();
        let e = ctx.make_expr(sp(), peeled, HirExprKind::Deref(Box::new(addr)));
        assert_eq!(e.ty, HirType::I32);
    }

    // Regression: `*42` must diagnose rather than propagate the
    // integer type.
    #[test]
    fn dereference_non_pointer_errors() {
        let mut ctx = LowerCtx::new();
        let e = dereference(&mut ctx, &int(42), sp());
        assert_eq!(e.ty, HirType::Error);
        assert!(!ctx.errors.is_empty());
    }

    // Regression: refcount ops require HeapShared.
    #[test]
    fn refcount_on_int_errors() {
        let mut ctx = LowerCtx::new();
        let _ = refcount_inc(&mut ctx, &int(0), sp());
        assert!(!ctx.errors.is_empty());
    }

    /// Bind `p : ptr<i8>` in scope and return an identifier reading it.
    fn raw_ptr_local(ctx: &mut LowerCtx) -> Expression {
        use crate::hir_builder::scope::{Symbol, SymbolKind};

        ctx.fn_ctx.scope.declare(
            "p".into(),
            Symbol {
                kind: SymbolKind::Local(LocalId::new(0)),
                ty: HirType::Ptr(Some(Box::new(HirType::I8))),
                mutability: Mutability::Mutable,
            },
        );
        Expression::new(ExpressionKind::Identifier("p".into()), sp(), NodeId::new(0))
    }

    /// Memory-safety regression: dereferencing a raw `ptr<T>` outside an
    /// `unsafe` block is E0707.
    #[test]
    fn deref_raw_ptr_outside_unsafe_is_rejected() {
        let mut ctx = LowerCtx::new();
        let p = raw_ptr_local(&mut ctx);
        let _ = dereference(&mut ctx, &p, sp());
        assert!(
            ctx.errors.iter().any(|d| d.code == ErrorCode::E0707),
            "expected E0707, got {:?}",
            ctx.errors
        );
    }

    /// The same deref is accepted inside `unsafe`.
    #[test]
    fn deref_raw_ptr_inside_unsafe_is_allowed() {
        let mut ctx = LowerCtx::new();
        let p = raw_ptr_local(&mut ctx);
        ctx.with_unsafe(|ctx| {
            let _ = dereference(ctx, &p, sp());
        });
        assert!(
            !ctx.errors.iter().any(|d| d.code == ErrorCode::E0707),
            "no E0707 expected inside unsafe, got {:?}",
            ctx.errors
        );
    }
}
