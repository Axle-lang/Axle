//! Heap / arena / stack allocation expressions: `new`, `malloc`,
//! arena-allocated constructors, and struct literals.
//!
//! These variants decide **where** a value is stored. The AST has
//! already tagged which flavour by the syntactic form; HIR keeps
//! the distinction in its variant (`HeapAlloc`, `ArenaAlloc`,
//! `MallocArray`, `StructInit`) so later passes can reason about
//! ownership directly from the HIR shape.
//!
//! As with calls, the `TypeId` for the allocated type is a
//! placeholder until the type table on `HirProgram` is populated —
//! the children of the expression are still walked so their type
//! info propagates.

use super::super::ctx::SemaCtx;
use super::super::types::resolve_type;
use super::convert_expression;
use crate::error::SemanticError;
use axle_ast::expression::FieldInit;
use axle_ast::types::AxleType;
use axle_ast::Expression as AstExpression;
use axle_common::Span;
use axle_hir::{ArenaId, HirExpr, HirExprKind, HirFieldInit, HirType, TypeId};

/// `new ClassName(args)` → heap-allocated object with a known type.
pub fn new_expr(
    ctx: &mut SemaCtx,
    class_name: &str,
    args: &[AstExpression],
    span: Span,
) -> HirExpr {
    let ty_id = match ctx.types_by_name.get(class_name).copied() {
        Some(id) => id,
        None => {
            ctx.err(SemanticError::undefined_type(class_name, span));
            for a in args {
                let _ = convert_expression(ctx, a);
            }
            return HirExpr::error(ctx.alloc_hir_node_id(), span, HirType::Unit);
        }
    };
    let hir_args = args.iter().map(|a| convert_expression(ctx, a)).collect();
    HirExpr::new(
        ctx.alloc_hir_node_id(),
        span,
        HirType::HeapOwned(Box::new(HirType::User(ty_id))),
        HirExprKind::HeapAlloc {
            ty: ty_id,
            args: hir_args,
        },
    )
}

/// Compiler-inserted arena allocation (pass 5 decides to keep an
/// object stack-local in its arena).
pub fn arena_allocate(
    ctx: &mut SemaCtx,
    class_name: &str,
    args: &[AstExpression],
    span: Span,
) -> HirExpr {
    let ty_id = match ctx.types_by_name.get(class_name).copied() {
        Some(id) => id,
        None => {
            ctx.err(SemanticError::undefined_type(class_name, span));
            for a in args {
                let _ = convert_expression(ctx, a);
            }
            return HirExpr::error(ctx.alloc_hir_node_id(), span, HirType::Unit);
        }
    };
    let hir_args = args.iter().map(|a| convert_expression(ctx, a)).collect();
    HirExpr::new(
        ctx.alloc_hir_node_id(),
        span,
        HirType::ArenaRef(Box::new(HirType::User(ty_id)), ArenaId::new(0)),
        HirExprKind::ArenaAlloc {
            ty: ty_id,
            args: hir_args,
            arena: ArenaId::new(0),
        },
    )
}

/// `malloc<T>(count)` — typed-count array allocation on the heap.
pub fn malloc(
    ctx: &mut SemaCtx,
    target: &AxleType,
    count: &AstExpression,
    span: Span,
) -> HirExpr {
    let elem = resolve_type(ctx, target, span);
    let count_hir = convert_expression(ctx, count);
    HirExpr::new(
        ctx.alloc_hir_node_id(),
        span,
        HirType::HeapOwned(Box::new(elem.clone())),
        HirExprKind::MallocArray {
            elem,
            count: Box::new(count_hir),
        },
    )
}

/// `StructName { field: value, ... }` — struct literal.
pub fn struct_init(
    ctx: &mut SemaCtx,
    name: &str,
    fields: &[FieldInit],
    span: Span,
) -> HirExpr {
    let ty_id = match ctx.types_by_name.get(name).copied() {
        Some(id) => id,
        None => {
            ctx.err(SemanticError::undefined_type(name, span));
            for f in fields {
                let _ = convert_expression(ctx, &f.value);
            }
            return HirExpr::error(ctx.alloc_hir_node_id(), span, HirType::Unit);
        }
    };
    let hir_fields = fields
        .iter()
        .enumerate()
        .map(|(i, f)| HirFieldInit {
            index: i as u32,
            value: convert_expression(ctx, &f.value),
            span: f.span,
        })
        .collect();
    HirExpr::new(
        ctx.alloc_hir_node_id(),
        span,
        HirType::User(ty_id),
        HirExprKind::StructInit {
            ty: ty_id,
            fields: hir_fields,
        },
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
    fn new_emits_heap_alloc() {
        let mut ctx = SemaCtx::new();
        let point_id = TypeId::new(0);
        ctx.types_by_name.insert("Point".into(), point_id);
        let e = new_expr(&mut ctx, "Point", &[int(1), int(2)], sp());
        let HirExprKind::HeapAlloc { ty, args } = e.kind else {
            panic!("expected HeapAlloc node");
        };
        assert_eq!(ty, point_id);
        assert_eq!(args.len(), 2);
        assert!(ctx.errors.is_empty());
    }

    #[test]
    fn new_emits_error_for_unknown_type() {
        let mut ctx = SemaCtx::new();
        let e = new_expr(&mut ctx, "Ghost", &[int(1)], sp());
        assert!(matches!(e.kind, HirExprKind::Error));
        assert_eq!(ctx.errors.len(), 1);
    }

    #[test]
    fn malloc_wraps_elem_type_in_heap_owned() {
        let mut ctx = SemaCtx::new();
        let e = malloc(&mut ctx, &AxleType::I32, &int(10), sp());
        assert_eq!(e.ty, HirType::HeapOwned(Box::new(HirType::I32)));
        let HirExprKind::MallocArray { elem, .. } = e.kind else {
            panic!();
        };
        assert_eq!(elem, HirType::I32);
    }

    #[test]
    fn struct_init_indexes_fields_in_order() {
        let mut ctx = SemaCtx::new();
        ctx.types_by_name.insert("Point".into(), TypeId::new(0));
        let fields = vec![
            FieldInit {
                name: "x".into(),
                value: int(1),
                span: sp(),
            },
            FieldInit {
                name: "y".into(),
                value: int(2),
                span: sp(),
            },
        ];
        let e = struct_init(&mut ctx, "Point", &fields, sp());
        let HirExprKind::StructInit { fields, .. } = e.kind else {
            panic!("expected StructInit node");
        };
        assert_eq!(fields[0].index, 0);
        assert_eq!(fields[1].index, 1);
        assert!(ctx.errors.is_empty());
    }

    #[test]
    fn struct_init_emits_error_for_unknown_type() {
        let mut ctx = SemaCtx::new();
        let fields = vec![FieldInit { name: "x".into(), value: int(1), span: sp() }];
        let e = struct_init(&mut ctx, "Ghost", &fields, sp());
        assert!(matches!(e.kind, HirExprKind::Error));
        assert_eq!(ctx.errors.len(), 1);
    }

    #[test]
    fn arena_allocate_carries_arena_id() {
        let mut ctx = SemaCtx::new();
        ctx.types_by_name.insert("Point".into(), TypeId::new(0));
        let e = arena_allocate(&mut ctx, "Point", &[int(1)], sp());
        assert!(matches!(e.kind, HirExprKind::ArenaAlloc { .. }));
        assert!(ctx.errors.is_empty());
    }

    #[test]
    fn arena_allocate_emits_error_for_unknown_type() {
        let mut ctx = SemaCtx::new();
        let e = arena_allocate(&mut ctx, "Ghost", &[], sp());
        assert!(matches!(e.kind, HirExprKind::Error));
        assert_eq!(ctx.errors.len(), 1);
    }
}
