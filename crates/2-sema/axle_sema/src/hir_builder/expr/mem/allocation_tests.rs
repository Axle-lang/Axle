//! Unit tests for new/arena/malloc/struct_init lowering.

use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr::mem::allocation::*;
use axle_ast::expression::FieldInit;
use axle_ast::types::AxleType;
use axle_ast::{Expression, ExpressionKind, NodeId};
use axle_diagnostics::Span;
use axle_hir::{HirExprKind, HirType, TypeId};

fn sp() -> Span {
    Span::new(0, 1)
}

fn int(v: i128) -> Expression {
    Expression::new(ExpressionKind::IntLiteral(v), sp(), NodeId::new(0))
}

#[test]
fn new_emits_heap_alloc() {
    let mut ctx = LowerCtx::new();
    let point_id = TypeId::new(0);
    ctx.naming.ids.insert_type("Point".into(), point_id);
    let e = new_expr(&mut ctx, "Point", &[int(1), int(2)], &[], false, sp());
    let HirExprKind::HeapAlloc(alloc) = e.kind else {
        panic!("expected HeapAlloc node");
    };
    assert_eq!(alloc.ty, point_id);
    assert_eq!(alloc.args.len(), 2);
    assert!(ctx.errors.is_empty());
}

#[test]
fn new_emits_error_for_unknown_type() {
    let mut ctx = LowerCtx::new();
    let e = new_expr(&mut ctx, "Ghost", &[int(1)], &[], false, sp());
    assert!(matches!(e.kind, HirExprKind::Error));
    assert_eq!(ctx.errors.len(), 1);
}

// An unknown GENERIC type must diagnose, mirroring the non-generic
// `new Ghost(...)` E0014 path; the generic branch must not swallow the
// miss silently.
#[test]
fn test_new_generic_unknown_type_emits_undefined_type() {
    let mut ctx = LowerCtx::new();
    let e = new_expr(&mut ctx, "Ghost", &[int(1)], &[AxleType::I32], false, sp());
    assert!(matches!(e.kind, HirExprKind::Error));
    assert_eq!(
        ctx.errors.len(),
        1,
        "new Ghost<i32>() must emit exactly one diagnostic, got {:?}",
        ctx.errors
    );
    assert!(
        ctx.errors[0].code == crate::error::ErrorCode::E0014,
        "expected E0014 (undefined type), got {:?}",
        ctx.errors
    );
}

#[test]
fn malloc_wraps_elem_type_in_heap_owned() {
    let mut ctx = LowerCtx::new();
    let e = malloc(&mut ctx, &AxleType::I32, &int(10), sp());
    assert_eq!(e.ty, HirType::HeapOwned(Box::new(HirType::I32)));
    let HirExprKind::MallocArray(m) = e.kind else {
        panic!();
    };
    assert_eq!(m.elem, HirType::I32);
}

// A non-storable (`Unit`) element must be rejected with a front-end
// diagnostic, not deferred to a codegen internal error.
// `malloc<void>(n)` resolves the element to `Unit`.
#[test]
fn test_malloc_unit_element_emits_error() {
    let mut ctx = LowerCtx::new();
    let e = malloc(&mut ctx, &AxleType::Void, &int(4), sp());
    assert!(matches!(e.kind, HirExprKind::Error));
    assert!(
        !ctx.errors.is_empty(),
        "malloc<void>(n) must emit a sema diagnostic for the unsized element"
    );
}

fn seed_point_layout(ctx: &mut LowerCtx) -> TypeId {
    let id = TypeId::new(0);
    ctx.naming.ids.insert_type("Point".into(), id);
    ctx.naming.sigs.field_layouts.insert(
        id,
        vec![
            crate::hir_builder::ctx::FieldLayoutEntry {
                name: "x".into(),
                ty: HirType::I32,
                visibility: axle_ast::Visibility::Public,
                is_readonly: false,
            },
            crate::hir_builder::ctx::FieldLayoutEntry {
                name: "y".into(),
                ty: HirType::I32,
                visibility: axle_ast::Visibility::Public,
                is_readonly: false,
            },
        ],
    );
    id
}

#[test]
fn struct_init_indexes_fields_in_order() {
    let mut ctx = LowerCtx::new();
    seed_point_layout(&mut ctx);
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
    let e = struct_init(&mut ctx, "Point", &fields, sp(), sp());
    let HirExprKind::StructInit(s) = e.kind else {
        panic!("expected StructInit node");
    };
    assert_eq!(s.fields[0].index, 0);
    assert_eq!(s.fields[1].index, 1);
    assert!(ctx.errors.is_empty());
}

// Regression: writing fields out of declaration order must map
// each name back to its real layout index.
#[test]
fn struct_init_respects_field_names_not_write_order() {
    let mut ctx = LowerCtx::new();
    seed_point_layout(&mut ctx);
    let fields = vec![
        FieldInit {
            name: "y".into(),
            value: int(2),
            span: sp(),
        },
        FieldInit {
            name: "x".into(),
            value: int(1),
            span: sp(),
        },
    ];
    let e = struct_init(&mut ctx, "Point", &fields, sp(), sp());
    let HirExprKind::StructInit(s) = e.kind else {
        panic!("expected StructInit node");
    };
    // First init writes field `y`, which the layout says is index 1.
    assert_eq!(s.fields[0].index, 1);
    assert_eq!(s.fields[1].index, 0);
    assert!(ctx.errors.is_empty());
}

#[test]
fn struct_init_rejects_unknown_field_name() {
    let mut ctx = LowerCtx::new();
    seed_point_layout(&mut ctx);
    let fields = vec![FieldInit {
        name: "z".into(),
        value: int(99),
        span: sp(),
    }];
    let _ = struct_init(&mut ctx, "Point", &fields, sp(), sp());
    // Two independent facts, each worth its own message: `z` is not a field
    // of `Point`, and the literal supplied neither of the two that are. A
    // name that missed the layout writes no slot, so it cannot stand in for
    // one — reporting only the unknown name would leave the reader thinking
    // a rename is the whole fix.
    assert_eq!(ctx.errors.len(), 2);
    assert!(ctx.errors[0].message.contains("`z`"));
    assert!(
        ctx.errors[1].message.contains("`x`") && ctx.errors[1].message.contains("`y`"),
        "the omission must name both unwritten fields, got {:?}",
        ctx.errors[1].message
    );
}

#[test]
fn struct_init_emits_error_for_unknown_type() {
    let mut ctx = LowerCtx::new();
    let fields = vec![FieldInit {
        name: "x".into(),
        value: int(1),
        span: sp(),
    }];
    let e = struct_init(&mut ctx, "Ghost", &fields, sp(), sp());
    assert!(matches!(e.kind, HirExprKind::Error));
    assert_eq!(ctx.errors.len(), 1);
}

#[test]
fn arena_allocate_carries_arena_id() {
    let mut ctx = LowerCtx::new();
    ctx.naming.ids.insert_type("Point".into(), TypeId::new(0));
    let e = arena_allocate(&mut ctx, "Point", &[int(1)], &[], sp());
    assert!(matches!(e.kind, HirExprKind::ArenaAlloc { .. }));
    assert!(ctx.errors.is_empty());
}

#[test]
fn arena_allocate_emits_error_for_unknown_type() {
    let mut ctx = LowerCtx::new();
    let e = arena_allocate(&mut ctx, "Ghost", &[], &[], sp());
    assert!(matches!(e.kind, HirExprKind::Error));
    assert_eq!(ctx.errors.len(), 1);
}

/// The omitted-field list is prose, not a debug dump: singular for one,
/// `and` for two, and an Oxford comma from three on. Rendering is exercised
/// directly because the shapes past two never appear in a hand-built
/// `LowerCtx` test and would otherwise be unchecked until a user hit one.
#[test]
fn test_render_field_list_reads_as_a_sentence_at_every_arity() {
    assert_eq!(render_field_list(&[]), "");
    assert_eq!(render_field_list(&["x"]), "field `x`");
    assert_eq!(render_field_list(&["x", "y"]), "fields `x` and `y`");
    assert_eq!(
        render_field_list(&["x", "y", "z"]),
        "fields `x`, `y`, and `z`"
    );
}
