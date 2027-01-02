//! Pointer single-operand expressions:
//! `&x`, `*p`, plus the compiler-inserted `RefcountInc` /
//! `RefcountDec` wrappers.
//!
//! All of these recurse on a single operand and emit the matching
//! HIR variant. Their HIR types are derived structurally:
//!
//! - `&x` → `HeapOwned(inner)` — refined to `HeapShared` / `ArenaRef` /
//!   `Borrow` by escape analysis.
//! - `*p` → what [`Pointee`] says it names: a value read at the address, or an
//!   object, which is reached and never loaded.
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

use axle_diagnostics::Span;
use axle_hir_core::ty::HirType;

use axle_ast::expression::Expression as AstExpression;
use axle_hir::expr::{Binding, HirExpr, HirExprKind};

use super::pointee::Pointee;
use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr::convert_expression;
use crate::hir_builder::expr::mem::{shared_array, shared_object};

pub(crate) fn address_of(ctx: &mut LowerCtx, operand: &AstExpression, span: Span) -> HirExpr {
    let inner = convert_expression(ctx, operand);
    if !ctx.in_unsafe() {
        ctx.err(SemanticError::address_of_outside_unsafe(span));
    }
    // `&x` is a write channel: a later store through the pointer can move `x`
    // past a proof made earlier, so the facts keyed on that binding go.
    if let Some(binding) = Binding::named_by(&inner) {
        ctx.fn_ctx.bounds_scope.invalidate_place(binding);
    }
    let ty = HirType::HeapOwned(Box::new(inner.ty.clone()));
    ctx.make_expr(span, ty, HirExprKind::AddrOf(Box::new(inner)))
}

pub(crate) fn dereference(ctx: &mut LowerCtx, operand: &AstExpression, span: Span) -> HirExpr {
    let inner = convert_expression(ctx, operand);
    let ty = match Pointee::behind(ctx, &inner, "reading through a pointer", span) {
        Some(Pointee::Itself) => return inner,
        Some(Pointee::Lent) => return lent_payload(ctx, inner, span),
        Some(Pointee::Stored(value)) => value,
        None => {
            // An operand that failed to lower has said why.
            if !inner.is_recovery_placeholder() {
                let inner_p = ctx.pretty_type(&inner.ty);
                ctx.err(SemanticError::deref_non_pointer(&inner_p, span));
            }
            HirType::Error
        }
    };
    ctx.make_expr(span, ty, HirExprKind::Deref(Box::new(inner)))
}

/// What the `Shared<T>` `handle` holds, as the loan its readers take. `span` is the whole
/// `*handle`: a refusal of the loan points at the star too.
fn lent_payload(ctx: &mut LowerCtx, handle: HirExpr, span: Span) -> HirExpr {
    let handle = shared_array::array_view(ctx, handle);
    let mut view = shared_object::object_view(ctx, handle);
    view.span = span;
    view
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
            nullability: inner.operand_nullability_with(|_| None),
            class_id,
            last_drop: Default::default(),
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
    use axle_hir_core::ids::LocalId;

    use axle_ast::declaration::Mutability;
    use axle_ast::expression::{Expression, ExpressionKind};
    use axle_ast::NodeId;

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
        let e = ctx.with_unsafe(|ctx| address_of(ctx, &int(1), sp()));
        assert_eq!(e.ty, HirType::HeapOwned(Box::new(HirType::I32)));
    }

    #[test]
    fn test_address_of_outside_unsafe_is_refused_once() {
        let mut ctx = LowerCtx::new();
        let e = address_of(&mut ctx, &int(1), sp());
        assert_eq!(e.ty, HirType::HeapOwned(Box::new(HirType::I32)));
        let codes: Vec<_> = ctx.errors.iter().map(|error| error.code).collect();
        assert_eq!(codes, [ErrorCode::E0707]);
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
        let e = ctx.with_unsafe(|ctx| address_of(ctx, &ghost, sp()));
        assert!(matches!(e.kind, HirExprKind::AddrOf(_)));
        assert!(
            !ctx.errors.is_empty(),
            "the undefined operand must have produced a diagnostic"
        );
    }

    #[test]
    fn dereference_peels_one_level() {
        let mut ctx = LowerCtx::new();
        let addr = ctx.with_unsafe(|ctx| address_of(ctx, &int(1), sp()));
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
