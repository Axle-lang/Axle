//! Unit tests of the `collections` module.

use axle_hir_core::ids::LocalId;
use axle_hir_core::stamp::Stamped;
use axle_hir_core::verdict::{BoundsCheckPolicy, HirLenSource};

use axle_ast::declaration::Mutability;

use super::*;
use crate::hir_builder::expr::leaves::literals;

fn sp() -> Span {
    Span::new(0, 1)
}

fn int_ast(v: i128) -> AstExpression {
    use axle_ast::expression::{Expression, ExpressionKind};
    use axle_ast::NodeId;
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
    use axle_ast::expression::{Expression, ExpressionKind};
    use axle_ast::NodeId;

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
            idx_signedness: IndexSignedness::default(),
            check: Stamped::conservative(BoundsCheckPolicy::Checked),
            len_source: HirLenSource::Unknown,
            bytes: AccessBytes::default(),
        }),
    );
    assert_eq!(e.ty, HirType::I32);
}

/// A class field of fixed array type takes its own elements as the
/// initialiser, at every declared `N` — no size builds a heap buffer whose
/// pointer an inline place could not receive.
///
/// The value must come out as an `ArrayInit` of exactly `N`, typed
/// `[N x T]`, so the value's shape *is* the place's. The count matters as
/// much as the shape: filling 64 elements of a 65-element place would leave
/// the last slot whatever the object was zeroed with.
#[test]
fn test_array_repeat_into_inline_place_builds_the_place_elements() {
    use axle_ast::expression::{Expression, ExpressionKind};
    use axle_ast::NodeId;

    for count in [1u64, 64, 65, 4096] {
        let mut ctx = LowerCtx::new();
        let value = int_ast(0);
        let count_ast = Expression::new(
            ExpressionKind::IntLiteral(count as i128),
            sp(),
            NodeId::new(0),
        );
        let e = array_repeat_with_target(
            &mut ctx,
            &value,
            &count_ast,
            Some(&HirType::U8),
            ArrayRepeatSlot::Inline { count },
            sp(),
        );
        match &e.kind {
            HirExprKind::ArrayInit(elems) => assert_eq!(
                elems.len() as u64,
                count,
                "an inline place of {count} elements takes {count} elements"
            ),
            other => panic!("expected ArrayInit for inline {count}, got {other:?}"),
        }
        assert_eq!(
            e.ty,
            HirType::Array {
                elem: Box::new(HirType::U8),
                size: ArraySize::Static(count),
            },
            "the initialiser's type must be the place's own type"
        );
    }
}

/// A count that does not name the place's size is left as it stands: the
/// mismatch belongs to the assignment's type comparison, and a fill of the
/// place's length invented here would leave the last slots unwritten while
/// silencing the mismatch that says so.
#[test]
fn test_array_repeat_into_inline_place_with_a_mismatched_count_keeps_its_own() {
    use axle_ast::expression::{Expression, ExpressionKind};
    use axle_ast::NodeId;

    let mut ctx = LowerCtx::new();
    let value = int_ast(0);
    let count = Expression::new(ExpressionKind::IntLiteral(65), sp(), NodeId::new(0));
    let e = array_repeat_with_target(
        &mut ctx,
        &value,
        &count,
        Some(&HirType::U8),
        ArrayRepeatSlot::Inline { count: 128 },
        sp(),
    );
    assert!(
        matches!(e.ty, HirType::HeapOwned(_)),
        "a 65-element fill is no 128-element place, so it keeps the shape its \
             own count gives it — the assignment reports the mismatch. Got {:?}",
        e.ty
    );
}

/// The fill is repeated N times, so a fill that reads or calls is refused:
/// N evaluations where the author wrote one is a difference no later pass
/// can see, and silently allocating a buffer instead puts a pointer in a
/// place only element storage fits.
#[test]
fn test_array_repeat_into_inline_place_with_a_runtime_fill_reports_e0773() {
    use axle_ast::expression::{Expression, ExpressionKind};
    use axle_ast::NodeId;

    let mut ctx = LowerCtx::new();
    let value = int_ast(0);
    let count = Expression::new(ExpressionKind::IntLiteral(128), sp(), NodeId::new(0));
    let _ = array_repeat_with_target(
        &mut ctx,
        &value,
        &count,
        Some(&HirType::U8),
        ArrayRepeatSlot::Inline { count: 128 },
        sp(),
    );
    assert!(
        ctx.errors.is_empty(),
        "a constant fill is what an inline place accepts"
    );

    // An identifier fill stands in for any value the author did not bake in.
    let mut ctx = LowerCtx::new();
    let runtime = Expression::new(
        ExpressionKind::Identifier("v".to_string()),
        sp(),
        NodeId::new(0),
    );
    let _ = array_repeat_with_target(
        &mut ctx,
        &runtime,
        &count,
        Some(&HirType::U8),
        ArrayRepeatSlot::Inline { count: 128 },
        sp(),
    );
    assert!(
        ctx.errors
            .iter()
            .any(|e| e.code == crate::error::ErrorCode::E0773),
        "a non-constant fill of an inline place must be refused, got {:?}",
        ctx.errors
    );
}

/// No declared place is the old behaviour, unchanged: past the small-count
/// cap the initialiser is still an owning heap buffer. Reading the slot as
/// `Free` is what keeps a local `let a : T[] = T[N](v)` on the heap.
#[test]
fn test_array_repeat_without_a_declared_place_keeps_the_heap_above_the_cap() {
    use axle_ast::expression::{Expression, ExpressionKind};
    use axle_ast::NodeId;

    let mut ctx = LowerCtx::new();
    let value = int_ast(0);
    let count = Expression::new(ExpressionKind::IntLiteral(65), sp(), NodeId::new(0));
    let e = array_repeat_with_target(
        &mut ctx,
        &value,
        &count,
        Some(&HirType::U8),
        ArrayRepeatSlot::Free,
        sp(),
    );
    assert!(
        matches!(e.ty, HirType::HeapOwned(_)),
        "a place-free 65-element repeat stays a heap buffer, got {:?}",
        e.ty
    );
}

/// `i32[3]` with a literal value should lower to `ArrayInit`
/// (stack) rather than `ArrayRepeat` (heap), so tight loops
/// don't pay a malloc per iteration.
#[test]
fn array_repeat_with_small_count_promotes_to_stack_array_init() {
    use axle_ast::expression::{Expression, ExpressionKind};
    use axle_ast::NodeId;

    let mut ctx = LowerCtx::new();
    let value = int_ast(0);
    let count = Expression::new(ExpressionKind::IntLiteral(3), sp(), NodeId::new(0));
    let e = array_repeat(&mut ctx, &value, &count, sp());
    match &e.kind {
        HirExprKind::ArrayInit(elems) => {
            assert_eq!(elems.len(), 3, "should have cloned the value 3 times");
        }
        other => panic!("expected ArrayInit (stack), got {:?}", other),
    }
    assert!(
        matches!(e.ty, HirType::Array { .. }),
        "stack-promoted T[N] must carry HirType::Array, got {:?}",
        e.ty
    );
}

/// Regression guard: `bool[2_000_000]` would blow the
/// Windows 1 MiB stack on entry. Must stay heap-backed.
#[test]
fn array_repeat_with_huge_count_stays_heap_owned() {
    use axle_ast::expression::{Expression, ExpressionKind};
    use axle_ast::NodeId;

    let mut ctx = LowerCtx::new();
    let value = Expression::new(ExpressionKind::BoolLiteral(false), sp(), NodeId::new(0));
    let count = Expression::new(ExpressionKind::IntLiteral(2_000_000), sp(), NodeId::new(0));
    let e = array_repeat(&mut ctx, &value, &count, sp());
    match &e.ty {
        HirType::HeapOwned(_) => {}
        other => panic!("expected HeapOwned for huge array, got {:?}", other),
    }
    assert!(
        matches!(e.kind, HirExprKind::ArrayRepeat { .. }),
        "huge array must remain ArrayRepeat (heap), got {:?}",
        e.kind
    );
}

/// Regression guard: a non-primitive element type (e.g. a
/// user class) doesn't have a known size at sema time; the
/// stack-promotion heuristic must skip it and fall back to
/// the heap path.
#[test]
fn array_repeat_with_non_primitive_element_stays_heap_owned() {
    // `String[2]` — String is not in the primitive_byte_size
    // table, so it must stay heap-backed.
    use axle_ast::expression::{Expression, ExpressionKind};
    use axle_ast::NodeId;

    let mut ctx = LowerCtx::new();
    let value = Expression::new(
        ExpressionKind::StringLiteral("x".into()),
        sp(),
        NodeId::new(0),
    );
    let count = Expression::new(ExpressionKind::IntLiteral(2), sp(), NodeId::new(0));
    let e = array_repeat(&mut ctx, &value, &count, sp());
    assert!(
        matches!(e.kind, HirExprKind::ArrayRepeat { .. }),
        "non-primitive element should stay heap; got {:?}",
        e.kind
    );
}

#[test]
fn array_repeat_returns_heap_owned_of_value_type() {
    // `T[count](value)` should lower to `HeapOwned<elem>` where
    // `elem` is the value's HIR type.
    use axle_ast::expression::{Expression, ExpressionKind};
    use axle_ast::NodeId;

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
fn array_repeat_with_f32_target_retypes_fill_literal() {
    // `f32[100]` synthesises a `0.0` fill, which defaults to f64.
    // With the declared `f32` element threaded in as the target,
    // the constructor must produce `HeapOwned<f32>`, not f64 — the
    // `f32[100]` initializer regression.
    use axle_ast::expression::{Expression, ExpressionKind};
    use axle_ast::NodeId;

    let mut ctx = LowerCtx::new();
    let value = Expression::new(ExpressionKind::FloatLiteral(0.0), sp(), NodeId::new(0));
    let count = int_ast(100);
    let e = array_repeat_with_target(
        &mut ctx,
        &value,
        &count,
        Some(&HirType::F32),
        ArrayRepeatSlot::Free,
        sp(),
    );
    match &e.ty {
        HirType::HeapOwned(inner) => assert_eq!(**inner, HirType::F32),
        other => panic!("expected HeapOwned<f32>, got {:?}", other),
    }
}

#[test]
fn array_repeat_with_i8_target_retypes_fill_literal() {
    // Same shape for narrow ints: `i8[100]`'s `0` fill defaults to
    // i32; the i8 target must re-type it so the element matches.
    use axle_ast::expression::{Expression, ExpressionKind};
    use axle_ast::NodeId;

    let mut ctx = LowerCtx::new();
    let value = Expression::new(ExpressionKind::IntLiteral(0), sp(), NodeId::new(0));
    let count = int_ast(100);
    let e = array_repeat_with_target(
        &mut ctx,
        &value,
        &count,
        Some(&HirType::I8),
        ArrayRepeatSlot::Free,
        sp(),
    );
    match &e.ty {
        HirType::HeapOwned(inner) => assert_eq!(**inner, HirType::I8),
        other => panic!("expected HeapOwned<i8>, got {:?}", other),
    }
}

fn negated(operand: AstExpression) -> AstExpression {
    use axle_ast::expression::UnaryOp;
    use axle_ast::expression::{Expression, ExpressionKind};
    use axle_ast::NodeId;
    Expression::new(
        ExpressionKind::Unary {
            op: UnaryOp::Negate,
            operand: Box::new(operand),
        },
        sp(),
        NodeId::new(0),
    )
}

/// `-5` is a prefix operator over `5` in the AST; the declared element must
/// reach the number under it, or the fill stays an `i32` and the buffer
/// built for it is not the `i64[N]` the slot indexes.
#[test]
fn test_array_repeat_negative_fill_takes_declared_element_type() {
    let mut ctx = LowerCtx::new();
    let e = array_repeat_with_target(
        &mut ctx,
        &negated(int_ast(5)),
        &int_ast(300_000),
        Some(&HirType::I64),
        ArrayRepeatSlot::Free,
        sp(),
    );
    assert!(ctx.errors.is_empty(), "{:?}", ctx.errors);
    match &e.ty {
        HirType::HeapOwned(inner) => assert_eq!(**inner, HirType::I64),
        other => panic!("expected HeapOwned<i64>, got {:?}", other),
    }
}

/// A small negative fill is a constant, so it takes the stack form with the
/// negative value in every element.
#[test]
fn test_array_repeat_small_negative_fill_becomes_constant_elements() {
    let mut ctx = LowerCtx::new();
    let e = array_repeat_with_target(
        &mut ctx,
        &negated(int_ast(5)),
        &int_ast(8),
        Some(&HirType::I64),
        ArrayRepeatSlot::Free,
        sp(),
    );
    let HirExprKind::ArrayInit(elems) = &e.kind else {
        panic!("expected ArrayInit, got {:?}", e.kind);
    };
    assert_eq!(elems.len(), 8);
    assert!(elems
        .iter()
        .all(|el| el.ty == HirType::I64 && matches!(el.kind, HirExprKind::IntLiteral(-5))));
}

#[test]
fn test_array_repeat_negative_float_fill_takes_declared_f32() {
    use axle_ast::expression::{Expression, ExpressionKind};
    use axle_ast::NodeId;

    let mut ctx = LowerCtx::new();
    let fill = Expression::new(ExpressionKind::FloatLiteral(1.5), sp(), NodeId::new(0));
    let e = array_repeat_with_target(
        &mut ctx,
        &negated(fill),
        &int_ast(300_000),
        Some(&HirType::F32),
        ArrayRepeatSlot::Free,
        sp(),
    );
    match &e.ty {
        HirType::HeapOwned(inner) => assert_eq!(**inner, HirType::F32),
        other => panic!("expected HeapOwned<f32>, got {:?}", other),
    }
}

/// Boundary: `count == STACK_ARRAY_MAX_COUNT (64)` with an 8-byte
/// element (`i64`) totals exactly `STACK_ARRAY_BYTES_THRESHOLD`
/// (512). The `<=` comparison must keep it on the stack
/// (`ArrayInit`) — a regression to `<` would silently demote it to
/// the heap.
#[test]
fn test_array_repeat_at_count_and_bytes_threshold_stays_stack() {
    use axle_ast::expression::{Expression, ExpressionKind};
    use axle_ast::NodeId;

    let mut ctx = LowerCtx::new();
    // An i64 literal fill (8 bytes) × 64 = 512 bytes = threshold.
    let value = int_ast(0);
    let count = Expression::new(ExpressionKind::IntLiteral(64), sp(), NodeId::new(0));
    let e = array_repeat_with_target(
        &mut ctx,
        &value,
        &count,
        Some(&HirType::I64),
        ArrayRepeatSlot::Free,
        sp(),
    );
    match &e.kind {
        HirExprKind::ArrayInit(elems) => assert_eq!(elems.len(), 64),
        other => panic!("count==64 of i64 (512B) must stay stack, got {:?}", other),
    }
}

/// `headered` outranks stack promotion: a count and an element that would
/// otherwise be promoted must still be the heap-with-header form, because
/// the slot's free and bounds check read a `[capacity|length]` header a
/// promoted buffer does not carry — and that buffer dangles once its frame
/// pops. The promotion guard is the same one
/// `test_array_repeat_at_count_and_bytes_threshold_stays_stack` pins, so
/// the two together say the flag is what decides.
#[test]
fn test_array_repeat_headered_skips_stack_promotion() {
    use axle_ast::expression::{Expression, ExpressionKind};
    use axle_ast::NodeId;

    let mut ctx = LowerCtx::new();
    let value = int_ast(0);
    let count = Expression::new(ExpressionKind::IntLiteral(64), sp(), NodeId::new(0));
    let e = array_repeat_with_target(
        &mut ctx,
        &value,
        &count,
        Some(&HirType::I64),
        ArrayRepeatSlot::Header,
        sp(),
    );
    assert!(
        matches!(e.kind, HirExprKind::ArrayRepeat { .. }),
        "a headered repeat stays on the heap path, got {:?}",
        e.kind
    );
}

/// Boundary: `count == STACK_ARRAY_MAX_COUNT + 1 (65)` exceeds the
/// count cap and must fall back to the heap (`ArrayRepeat`),
/// regardless of the per-element byte total.
#[test]
fn test_array_repeat_above_count_threshold_is_heap() {
    use axle_ast::expression::{Expression, ExpressionKind};
    use axle_ast::NodeId;

    let mut ctx = LowerCtx::new();
    let value = int_ast(0);
    let count = Expression::new(ExpressionKind::IntLiteral(65), sp(), NodeId::new(0));
    let e = array_repeat_with_target(
        &mut ctx,
        &value,
        &count,
        Some(&HirType::I8),
        ArrayRepeatSlot::Free,
        sp(),
    );
    assert!(
        matches!(e.kind, HirExprKind::ArrayRepeat { .. }),
        "count==65 must spill to the heap, got {:?}",
        e.kind
    );
}

/// The third stack-promotion guard is purity: a non-literal fill
/// (here an identifier read) is not side-effect-free, so even a tiny
/// count must stay heap — cloning it N times at sema would change
/// the number of observed evaluations.
#[test]
fn test_array_repeat_with_impure_fill_stays_heap() {
    use axle_ast::expression::{Expression, ExpressionKind};
    use axle_ast::NodeId;

    let mut ctx = LowerCtx::new();
    // Bind `seed : i32` so the identifier fill resolves to a Local
    // (non-literal → impure for promotion purposes).
    use crate::hir_builder::scope::{Symbol, SymbolKind};

    ctx.fn_ctx.scope.declare(
        "seed".into(),
        Symbol {
            kind: SymbolKind::Local(LocalId::new(0)),
            ty: HirType::I32,
            mutability: Mutability::Mutable,
        },
    );
    let value = Expression::new(
        ExpressionKind::Identifier("seed".into()),
        sp(),
        NodeId::new(0),
    );
    let count = Expression::new(ExpressionKind::IntLiteral(3), sp(), NodeId::new(0));
    let e = array_repeat(&mut ctx, &value, &count, sp());
    assert!(
        matches!(e.kind, HirExprKind::ArrayRepeat { .. }),
        "an impure fill must stay heap even at count==3, got {:?}",
        e.kind
    );
}

#[test]
fn array_repeat_rejects_non_literal_count() {
    // `T[N]` requires a literal count; identifier expressions are
    // rejected at sema time.
    use axle_ast::expression::{Expression, ExpressionKind};
    use axle_ast::NodeId;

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
