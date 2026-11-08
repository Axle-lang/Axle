//! Unit tests for new/arena/malloc/struct_init lowering.

use axle_ast::types::AxleType;
use axle_ast::{Expression, ExpressionKind, NodeId};
use axle_diagnostics::Span;
use axle_hir::{ArrayInit, HirExprKind, HirType, TypeId};

use crate::error::ErrorCode;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr::mem::allocation::*;

fn sp() -> Span {
    Span::new(0, 1)
}

fn buffer<'a>(target: &'a AxleType, count: &'a Expression, init: ArrayInit) -> ArrayAllocation<'a> {
    ArrayAllocation {
        target,
        count,
        init,
    }
}

fn int(v: i128) -> Expression {
    Expression::new(ExpressionKind::IntLiteral(v), sp(), NodeId::new(0))
}

#[test]
fn new_emits_heap_alloc() {
    let mut ctx = LowerCtx::new();
    let point_id = TypeId::new(0);
    ctx.naming.ids.insert_type("Point".into(), point_id);
    let e = new_expr(
        &mut ctx,
        "Point",
        &[int(1), int(2)],
        &[],
        AllocShape::Heap,
        sp(),
    );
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
    let e = new_expr(&mut ctx, "Ghost", &[int(1)], &[], AllocShape::Heap, sp());
    assert!(matches!(e.kind, HirExprKind::Error));
    assert_eq!(ctx.errors.len(), 1);
}

// An unknown GENERIC type must diagnose, mirroring the non-generic
// `new Ghost(...)` E0014 path; the generic branch must not swallow the
// miss silently.
#[test]
fn test_new_generic_unknown_type_emits_undefined_type() {
    let mut ctx = LowerCtx::new();
    let e = new_expr(
        &mut ctx,
        "Ghost",
        &[int(1)],
        &[AxleType::I32],
        AllocShape::Heap,
        sp(),
    );
    assert!(matches!(e.kind, HirExprKind::Error));
    assert_eq!(
        ctx.errors.len(),
        1,
        "new Ghost<i32>() must emit exactly one diagnostic, got {:?}",
        ctx.errors
    );
    assert!(
        ctx.errors[0].code == ErrorCode::E0014,
        "expected E0014 (undefined type), got {:?}",
        ctx.errors
    );
}

/// `malloc<T>(n)` is typed as the dynamic array it allocates, not as a
/// pointer to one element: the buffer carries the `[capacity|length]` header
/// a `T[]` reads, and the spelling is what lets it be indexed, measured,
/// iterated and passed to a `T[]` parameter.
#[test]
fn test_malloc_types_its_result_as_a_dynamic_array() {
    let mut ctx = LowerCtx::new();
    let ten = int(10);
    let e = malloc(
        &mut ctx,
        buffer(&AxleType::I32, &ten, ArrayInit::Unspecified),
        sp(),
    );
    assert_eq!(
        e.ty,
        HirType::Array {
            elem: Box::new(HirType::I32),
            size: ArraySize::Dynamic,
        }
    );
    let HirExprKind::MallocArray(m) = e.kind else {
        panic!();
    };
    assert_eq!(m.elem, HirType::I32);
    assert_eq!(
        m.init,
        ArrayInit::Unspecified,
        "the stdlib's `malloc` leaves scalar slots uninitialised"
    );
}

/// `new T[n]` allocates the same buffer as `malloc<T>(n)` and promises its
/// slots are zero: the one difference between the two spellings is `init`, and
/// `alloc_routing` turns it into the zero-fill codegen emits.
#[test]
fn test_new_array_promises_zeroed_slots() {
    let mut ctx = LowerCtx::new();
    let four = int(4);
    let e = malloc(
        &mut ctx,
        buffer(&AxleType::I32, &four, ArrayInit::Zeroed),
        sp(),
    );
    let HirExprKind::MallocArray(m) = e.kind else {
        panic!("expected a MallocArray");
    };
    assert_eq!(m.init, ArrayInit::Zeroed);
    assert_eq!(m.elem, HirType::I32);
    assert_eq!(m.data_init, axle_hir::DataInit::Zeroed);
}

// A non-storable (`Unit`) element must be rejected with a front-end
// diagnostic, not deferred to a codegen internal error.
// `malloc<void>(n)` resolves the element to `Unit`.
#[test]
fn test_malloc_unit_element_emits_error() {
    let mut ctx = LowerCtx::new();
    let four = int(4);
    let e = malloc(
        &mut ctx,
        buffer(&AxleType::Void, &four, ArrayInit::Unspecified),
        sp(),
    );
    assert!(matches!(e.kind, HirExprKind::Error));
    assert!(
        !ctx.errors.is_empty(),
        "new void[n] must emit a sema diagnostic for the unsized element"
    );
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
