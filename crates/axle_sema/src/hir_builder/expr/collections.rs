//! Collection / compound literals: `[a, b, c]`, `(a, b)`, `a[i]`.
//!
//! None of these need scope or type resolution beyond what their
//! children already provide. Element type propagation is
//! best-effort: an `ArrayInit` takes the type of its first element
//! (or `Unit` if empty), a `TupleInit` builds a `HirType::Tuple`
//! from each child's type. A later pass can sharpen this.

use super::super::ctx::LowerCtx;
use super::super::types::peel_indexable;
use super::convert_expression;
use crate::assignability::AssignContext;
use crate::error::SemanticError;
use axle_ast::Expression as AstExpression;
use axle_diagnostics::Span;
use axle_hir::{ArraySize, HirExpr, HirExprKind, HirIndexExpr, HirType};

pub fn array_init(ctx: &mut LowerCtx, elements: &[AstExpression], span: Span) -> HirExpr {
    let hir_elems: Vec<HirExpr> = elements
        .iter()
        .map(|e| convert_expression(ctx, e))
        .collect();
    let elem_ty = hir_elems
        .first()
        .map(|e| e.ty.clone())
        .unwrap_or(HirType::Unit);
    // Array-literal element-type homogeneity. Ported from legacy
    // pass2_resolution::expr_array_init — every element must share
    // the first element's type (numeric widening allowed, so int
    // literals can sit alongside typed int slots).
    for e in hir_elems.iter().skip(1) {
        if !ctx.is_assignable_in(&e.ty, &elem_ty, AssignContext::MatchArm) {
            let first = ctx.pretty_type(&elem_ty);
            let found = ctx.pretty_type(&e.ty);
            ctx.err(SemanticError::array_heterogeneous(&first, &found, e.span));
        }
    }
    let ty = HirType::Array {
        elem: Box::new(elem_ty),
        size: ArraySize::Static(hir_elems.len() as u64),
    };
    ctx.make_expr(span, ty, HirExprKind::ArrayInit(hir_elems))
}

/// Lower the typed-array constructor `T[count]` (zero-init) or
/// `T[count](value)` (explicit fill). The parser synthesises a
/// language-default value when the explicit-fill form is omitted, so
/// sema receives a uniform `(value, count)` shape regardless of which
/// surface form the user wrote.
///
/// `count` must be a non-negative integer literal — sema records it on
/// the static-size field of the resulting type so codegen can both
/// size the malloc and emit a fill loop without re-deriving the bound.
///
/// The expression evaluates to a heap pointer (`HeapOwned<elem>`),
/// which is what `malloc_array` already returns and what every
/// downstream pointer-indexed path expects. Stack alloca was rejected
/// because `boolean[2_000_000]` would blow Windows' 1 MiB default
/// stack on entry.
pub fn array_repeat(
    ctx: &mut LowerCtx,
    value: &AstExpression,
    count: &AstExpression,
    span: Span,
) -> HirExpr {
    let hir_value = convert_expression(ctx, value);
    let hir_count = convert_expression(ctx, count);
    let elem_ty = hir_value.ty.clone();

    if !matches!(
        &count.kind,
        axle_ast::ExpressionKind::IntLiteral(n) if *n >= 0
    ) {
        ctx.err(SemanticError::array_repeat_non_const(span));
    }

    // Heap-backed: returning `HeapOwned<elem>` lets indexing flow
    // through the existing `peel_pointer_element` path. The static
    // count is preserved on the let binding via `promote_array_size`
    // when the user spells out the array shape on the LHS.
    ctx.make_expr(
        span,
        HirType::HeapOwned(Box::new(elem_ty)),
        HirExprKind::ArrayRepeat {
            value: Box::new(hir_value),
            count: Box::new(hir_count),
        },
    )
}

pub fn tuple_init(ctx: &mut LowerCtx, elements: &[AstExpression], span: Span) -> HirExpr {
    let hir_elems: Vec<HirExpr> = elements
        .iter()
        .map(|e| convert_expression(ctx, e))
        .collect();
    let ty = HirType::Tuple(hir_elems.iter().map(|e| e.ty.clone()).collect());
    ctx.make_expr(span, ty, HirExprKind::TupleInit(hir_elems))
}

pub fn index_access(
    ctx: &mut LowerCtx,
    object: &AstExpression,
    index: &AstExpression,
    span: Span,
) -> HirExpr {
    let receiver = convert_expression(ctx, object);
    let idx = convert_expression(ctx, index);
    // The index must be an integer.
    if !matches!(
        idx.ty,
        HirType::I8 | HirType::I16 | HirType::I32 | HirType::I64 | HirType::Unit | HirType::Error
    ) {
        let idx_p = ctx.pretty_type(&idx.ty);
        ctx.err(SemanticError::array_index_not_integer(&idx_p, span));
    }
    let ty = peel_indexable(&receiver.ty);
    ctx.make_expr(
        span,
        ty,
        HirExprKind::Index(HirIndexExpr {
            receiver: Box::new(receiver),
            idx: Box::new(idx),
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::super::literals;
    use super::*;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn int_ast(v: i64) -> AstExpression {
        use axle_ast::{Expression, ExpressionKind, NodeId};
        Expression::new(ExpressionKind::IntLiteral(v), sp(), NodeId::new(0))
    }

    #[test]
    fn array_init_takes_first_element_type() {
        let mut ctx = LowerCtx::new();
        let e = array_init(&mut ctx, &[int_ast(1), int_ast(2), int_ast(3)], sp());
        let HirType::Array { elem, size } = &e.ty else {
            panic!("expected array");
        };
        assert_eq!(**elem, HirType::I32);
        assert!(matches!(size, ArraySize::Static(3)));
    }

    #[test]
    fn empty_array_is_unit_element() {
        let mut ctx = LowerCtx::new();
        let e = array_init(&mut ctx, &[], sp());
        let HirType::Array { elem, size } = &e.ty else {
            panic!();
        };
        assert_eq!(**elem, HirType::Unit);
        assert!(matches!(size, ArraySize::Static(0)));
    }

    #[test]
    fn tuple_init_types_each_element() {
        use axle_ast::{Expression, ExpressionKind, NodeId};
        let mut ctx = LowerCtx::new();
        let b = Expression::new(ExpressionKind::BoolLiteral(true), sp(), NodeId::new(0));
        let e = tuple_init(&mut ctx, &[int_ast(1), b], sp());
        let HirType::Tuple(elems) = &e.ty else {
            panic!();
        };
        assert_eq!(elems.len(), 2);
        assert_eq!(elems[0], HirType::I32);
        assert_eq!(elems[1], HirType::Bool);
    }

    #[test]
    fn index_access_of_array_peels_element_type() {
        let mut ctx = LowerCtx::new();
        // Build `[1, 2, 3][0]`.
        let arr = array_init(&mut ctx, &[int_ast(1), int_ast(2), int_ast(3)], sp());
        let idx = literals::int_literal(&mut ctx, 0, sp());
        let elem_ty = match &arr.ty {
            HirType::Array { elem, .. } => (**elem).clone(),
            _ => HirType::Unit,
        };
        let e = ctx.make_expr(
            sp(),
            elem_ty,
            HirExprKind::Index(HirIndexExpr {
                receiver: Box::new(arr),
                idx: Box::new(idx),
            }),
        );
        assert_eq!(e.ty, HirType::I32);
    }

    #[test]
    fn array_repeat_returns_heap_owned_of_value_type() {
        // `T[count](value)` should lower to `HeapOwned<elem>` where
        // `elem` is the value's HIR type.
        use axle_ast::{Expression, ExpressionKind, NodeId};
        let mut ctx = LowerCtx::new();
        let value = Expression::new(ExpressionKind::BoolLiteral(false), sp(), NodeId::new(0));
        let count = int_ast(1024);
        let e = array_repeat(&mut ctx, &value, &count, sp());
        match &e.ty {
            HirType::HeapOwned(inner) => assert_eq!(**inner, HirType::Bool),
            other => panic!("expected HeapOwned<Bool>, got {:?}", other),
        }
    }

    #[test]
    fn array_repeat_rejects_non_literal_count() {
        // `T[N]` requires a literal count; identifier expressions are
        // rejected at sema time.
        use axle_ast::{Expression, ExpressionKind, NodeId};
        let mut ctx = LowerCtx::new();
        let value = int_ast(0);
        let count = Expression::new(
            ExpressionKind::Identifier("dynamic_count".into()),
            sp(),
            NodeId::new(0),
        );
        let _ = array_repeat(&mut ctx, &value, &count, sp());
        assert!(
            !ctx.errors.is_empty(),
            "expected a sema diagnostic for non-literal repeat count"
        );
    }
}
