//! Unit tests of the `type_ops` module.

use axle_hir_core::ids::TypeId;

use axle_ast::declaration::Mutability;
use axle_ast::expression::{Expression, ExpressionKind};
use axle_ast::NodeId;
use axle_hir::program::HirTypeDef;

use super::*;

fn sp() -> Span {
    Span::new(0, 1)
}

fn int(v: i128) -> Expression {
    Expression::new(ExpressionKind::IntLiteral(v), sp(), NodeId::new(0))
}

fn flt(v: f64) -> Expression {
    Expression::new(ExpressionKind::FloatLiteral(v), sp(), NodeId::new(0))
}

/// `f as iN` is the conversion itself — truncation toward zero, saturating —
/// and earns no diagnostic in user code.
#[test]
fn float_to_int_cast_is_a_float_to_int_cast() {
    for (target, expected) in [
        (AxleType::I32, CastKind::FloatToInt),
        (AxleType::I64, CastKind::FloatToInt),
    ] {
        let mut ctx = LowerCtx::new();
        let e = cast(&mut ctx, &flt(3.9), &target, sp());
        assert!(
            ctx.errors.is_empty(),
            "`f as iN` is the conversion, not a diagnostic: {:?}",
            ctx.errors
        );
        let HirExprKind::Cast(c) = e.kind else {
            panic!("expected a Cast node");
        };
        assert_eq!(c.kind, expected);
    }
}

/// `f as iN` lowers the same way whichever module wrote it — the
/// saturating `fptosi.sat` the stdlib's named roundings already reached.
/// The stdlib flag stopped deciding this pair the day the surface spelling
/// was admitted.
#[test]
fn float_to_int_cast_lowers_the_same_in_stdlib_and_user_code() {
    let mut user = LowerCtx::new();
    let e = cast(&mut user, &flt(3.9), &AxleType::I64, sp());
    let HirExprKind::Cast(c) = e.kind else {
        panic!("expected a Cast node");
    };
    assert_eq!(c.kind, CastKind::FloatToInt);

    let mut stdlib = LowerCtx::new();
    stdlib.opts.is_stdlib_module = true;
    let e = cast(&mut stdlib, &flt(3.9), &AxleType::I64, sp());
    let HirExprKind::Cast(c) = e.kind else {
        panic!("expected a Cast node");
    };
    assert_eq!(c.kind, CastKind::FloatToInt);
}

#[test]
fn i32_to_i64_is_widening() {
    let mut ctx = LowerCtx::new();
    let e = cast(&mut ctx, &int(1), &AxleType::I64, sp());
    let HirExprKind::Cast(c) = e.kind else {
        panic!();
    };
    assert_eq!(c.to, HirType::I64);
    assert_eq!(c.kind, CastKind::IntWidening);
}

#[test]
fn i32_to_f64_is_int_to_float() {
    let mut ctx = LowerCtx::new();
    let e = cast(&mut ctx, &int(1), &AxleType::F64, sp());
    let HirExprKind::Cast(c) = e.kind else {
        panic!();
    };
    assert_eq!(c.kind, CastKind::IntToFloat);
}

/// Regression: `int → bool` must be rejected at sema with a
/// diagnostic; returning `HirExprKind::Error` keeps codegen
/// from lowering it to a stray LLVM bitcast.
#[test]
fn int_to_bool_cast_is_rejected() {
    let mut ctx = LowerCtx::new();
    let e = cast(&mut ctx, &int(1), &AxleType::Boolean, sp());
    assert!(matches!(e.kind, HirExprKind::Error));
    assert_eq!(ctx.errors.len(), 1);
    assert!(
        ctx.errors[0].message.contains("invalid cast"),
        "expected invalid-cast diagnostic, got: {}",
        ctx.errors[0].message,
    );
}

/// Pointer ↔ pointer is still a legitimate Reinterpret — user
/// is explicitly saying "treat this address as a different
/// pointee type".
#[test]
fn pointer_to_pointer_cast_is_reinterpret() {
    let mut ctx = LowerCtx::new();
    // Resolve_type maps `ptr<i32>` via `AxleType::Pointer`.
    let from_ty = AxleType::Pointer(Some(Box::new(AxleType::I32)));
    let to_ty = AxleType::Pointer(Some(Box::new(AxleType::I64)));
    let source = Expression::new(ExpressionKind::IntLiteral(0), sp(), NodeId::new(0));
    // Wrap the int in a fake pointer-typed HIR slot by round-
    // tripping through resolve_type. Simpler: verify the
    // classifier directly.
    use crate::hir_builder::types::resolve_type;
    let from = resolve_type(&mut ctx, &from_ty, sp());
    let to = resolve_type(&mut ctx, &to_ty, sp());
    let kind = CastKind::between(&from, &to).expect("pointer cast should classify");
    assert_eq!(kind, CastKind::Reinterpret);
    // Silence the unused binding warning for `source`.
    let _ = source;
}

/// Memory-safety regression: a dynamic array decays to a raw `ptr`
/// for the FFI seam, but NEVER to another array nor to `i64`.
/// `i8[] as i32[]` would reinterpret the element stride over a
/// header'd buffer (then `b[i]` = out-of-bounds), and `array as i64`
/// would fabricate an address — both must stay unclassifiable so the
/// caller emits `invalid cast`. The `array → ptr` form is still
/// `unsafe`-gated by `cast()` (it cannot reach `CastKind::between`'s
/// result un-gated because `to` is `ptr`).
#[test]
fn dynamic_array_casts_only_to_ptr() {
    use axle_hir_core::ty::ArraySize;
    let dyn_arr = |elem| HirType::Array {
        elem: Box::new(elem),
        size: ArraySize::Dynamic,
    };
    let i8arr = dyn_arr(HirType::I8);
    let i32arr = dyn_arr(HirType::I32);

    assert_eq!(
        CastKind::between(&i8arr, &HirType::Ptr(None)),
        Some(CastKind::Reinterpret),
        "array → ptr is the FFI decay"
    );
    assert_eq!(
        CastKind::between(&i8arr, &i32arr),
        None,
        "array → array must be rejected (element-stride reinterpret = OOB)"
    );
    assert_eq!(
        CastKind::between(&i8arr, &HirType::I64),
        None,
        "array → i64 must be rejected (fabricated address)"
    );
}

/// A static array (`i8[N]`, inline, no heap buffer) does not decay
/// to `ptr` — only the dynamic `T[]` heap form does. Keeps the seam
/// narrow.
#[test]
fn static_array_does_not_decay_to_ptr() {
    use axle_hir_core::ty::ArraySize;
    let stat = HirType::Array {
        elem: Box::new(HirType::I8),
        size: ArraySize::Static(4),
    };
    assert_eq!(CastKind::between(&stat, &HirType::Ptr(None)), None);
}

#[test]
fn type_check_has_bool_type() {
    let mut ctx = LowerCtx::new();
    // `type_check` requires a registered user type as the
    // target; primitive / unresolved targets produce `HirExpr::Error`.
    ctx.naming.ids.insert_type("Animal".into(), TypeId::new(0));
    let ty = AxleType::Named {
        name: "Animal".into(),
        generic_args: vec![],
    };
    let e = type_check(&mut ctx, &int(1), &ty, sp());
    assert_eq!(e.ty, HirType::Bool);
    assert!(matches!(e.kind, HirExprKind::TypeCheck(_)));
}

#[test]
fn type_check_against_primitive_emits_error() {
    let mut ctx = LowerCtx::new();
    let e = type_check(&mut ctx, &int(1), &AxleType::I32, sp());
    assert!(matches!(e.kind, HirExprKind::Error));
    assert_eq!(ctx.errors.len(), 1);
}

/// An `enum` type def is recognised by `is_enum_type`; a non-enum
/// slot (or out-of-range id) is not.
#[test]
fn test_is_enum_type_recognises_enum_def() {
    let mut ctx = LowerCtx::new();
    let id = ctx.program.push_type(HirTypeDef::Enum {
        name: "Color".into(),
        backing: HirType::I32,
        implements: Vec::new(),
        methods: Vec::new(),
        variants: vec![],
        span: sp(),
    });
    assert!(is_enum_type(&ctx, id));
    // An id past the end degrades to `false`, never panics.
    assert!(!is_enum_type(&ctx, TypeId::new(9999)));
}

/// Casting an already-errored source must NOT cascade a second
/// `invalid cast` diagnostic — the caller already reported the
/// real fault that produced the `HirType::Error` source.
#[test]
fn test_cast_errored_source_does_not_cascade() {
    let mut ctx = LowerCtx::new();
    // `undefinedVar as i32` — the identifier miss is the one and
    // only diagnostic.
    let bad = Expression::new(
        ExpressionKind::Identifier("undefinedVar".into()),
        sp(),
        NodeId::new(0),
    );
    let e = cast(&mut ctx, &bad, &AxleType::I32, sp());
    assert!(matches!(e.kind, HirExprKind::Error));
    assert_eq!(
        ctx.errors.len(),
        1,
        "errored cast source must not stack a second diagnostic, got {:?}",
        ctx.errors
    );
}

/// Register a class named `name` with an optional base, returning its
/// `TypeId`. Used to build hierarchy fixtures for the cast classifier.
fn push_class(
    ctx: &mut LowerCtx,
    name: &str,
    base: Option<axle_hir_core::ids::TypeId>,
) -> axle_hir_core::ids::TypeId {
    ctx.program.push_type(HirTypeDef::Class {
        name: name.into(),
        base,
        traits: Vec::new(),
        fields: Vec::new(),
        methods: Vec::new(),
        type_params: Vec::new(),
        type_args: Vec::new(),
        template_id: None,
        span: sp(),
        facts: Default::default(),
    })
}

/// `enumVal as i32` is the FFI passerelle: an enum unwraps to its
/// backing integer width via `CastKind::EnumToInt`. Drives the full
/// `cast()` path off an enum-typed identifier so the dedicated
/// `EnumToInt` arm (not the structural classifier) is exercised.
#[test]
fn cast_enum_to_int_is_enum_to_int() {
    use axle_hir_core::ids::LocalId;

    use crate::hir_builder::scope::{Symbol, SymbolKind};

    let mut ctx = LowerCtx::new();
    let enum_id = ctx.program.push_type(HirTypeDef::Enum {
        name: "Color".into(),
        backing: HirType::I32,
        implements: Vec::new(),
        methods: Vec::new(),
        variants: vec![],
        span: sp(),
    });
    // Bind `c : Color` so the cast source lowers to `User(enum_id)`.
    ctx.fn_ctx.scope.declare(
        "c".into(),
        Symbol {
            kind: SymbolKind::Local(LocalId::new(0)),
            ty: HirType::User(enum_id),
            mutability: Mutability::Mutable,
        },
    );
    let src = Expression::new(ExpressionKind::Identifier("c".into()), sp(), NodeId::new(0));
    let e = cast(&mut ctx, &src, &AxleType::I32, sp());
    let HirExprKind::Cast(c) = e.kind else {
        panic!("expected a Cast node, got errors {:?}", ctx.errors);
    };
    assert_eq!(c.kind, CastKind::EnumToInt);
    assert_eq!(c.to, HirType::I32);
}

/// `child as Parent` (upcast) is a safe `Reinterpret`.
#[test]
fn classify_user_cast_upcast_is_reinterpret() {
    let mut ctx = LowerCtx::new();
    let parent = push_class(&mut ctx, "Animal", None);
    let child = push_class(&mut ctx, "Dog", Some(parent));
    let verdict = classify_user_cast(&ctx, &HirType::User(child), &HirType::User(parent));
    assert!(
        matches!(
            verdict,
            Some(UserCastVerdict::Accept(CastKind::Reinterpret))
        ),
        "child as Parent must be an accepted Reinterpret"
    );
}

/// `Parent as Child` (downcast) is rejected — sound only after an `is`
/// narrowing, which would make it an identity Reinterpret, so a
/// downcast reaching the classifier is by definition unproven.
#[test]
fn classify_user_cast_downcast_is_rejected() {
    let mut ctx = LowerCtx::new();
    let parent = push_class(&mut ctx, "Animal", None);
    let child = push_class(&mut ctx, "Dog", Some(parent));
    let verdict = classify_user_cast(&ctx, &HirType::User(parent), &HirType::User(child));
    assert!(
        matches!(
            verdict,
            Some(UserCastVerdict::Reject(UserCastReject::Downcast))
        ),
        "Parent as Child must be rejected as an unproven downcast"
    );
}

/// Two classes with no ancestor relationship — the cast can never
/// succeed at runtime, so it is rejected statically as `Unrelated`.
#[test]
fn classify_user_cast_unrelated_is_rejected() {
    let mut ctx = LowerCtx::new();
    let a = push_class(&mut ctx, "Cat", None);
    let b = push_class(&mut ctx, "Car", None);
    let verdict = classify_user_cast(&ctx, &HirType::User(a), &HirType::User(b));
    assert!(
        matches!(
            verdict,
            Some(UserCastVerdict::Reject(UserCastReject::Unrelated))
        ),
        "two unrelated classes must be rejected as Unrelated"
    );
}

/// Bind `p : i64` so a `p as ptr<i32>` source classifies as the
/// `i64 → ptr` reinterpret (only `i64` is the accepted int side).
fn declare_i64(ctx: &mut LowerCtx, name: &str) -> Expression {
    use axle_hir_core::ids::LocalId;

    use crate::hir_builder::scope::{Symbol, SymbolKind};

    ctx.fn_ctx.scope.declare(
        name.into(),
        Symbol {
            kind: SymbolKind::Local(LocalId::new(0)),
            ty: HirType::I64,
            mutability: Mutability::Mutable,
        },
    );
    Expression::new(
        ExpressionKind::Identifier(name.into()),
        sp(),
        NodeId::new(0),
    )
}

/// A `ptr` cast outside `unsafe` is rejected — fabricating or
/// reinterpreting an address defeats provenance / bounds tracking and
/// is only legal in an `unsafe` block.
#[test]
fn ptr_cast_outside_unsafe_is_rejected() {
    let mut ctx = LowerCtx::new(); // in_unsafe() == false
                                   // `p as ptr<i32>` with `p : i64` — a classifiable `i64 → ptr`
                                   // reinterpret whose raw-`ptr` target trips the unsafe gate.
    let src = declare_i64(&mut ctx, "p");
    let to_ty = AxleType::Pointer(Some(Box::new(AxleType::I32)));
    let e = cast(&mut ctx, &src, &to_ty, sp());
    assert!(matches!(e.kind, HirExprKind::Error));
    assert!(
        ctx.errors.iter().any(|d| d.message.contains("unsafe")),
        "a ptr cast outside unsafe must emit the raw-ptr-op diagnostic, got {:?}",
        ctx.errors
    );
}

/// The dual: the same `i64 → ptr` cast inside `unsafe` is accepted as
/// a `Reinterpret`.
#[test]
fn ptr_cast_inside_unsafe_is_reinterpret() {
    let mut ctx = LowerCtx::new();
    let src = declare_i64(&mut ctx, "p");
    let to_ty = AxleType::Pointer(Some(Box::new(AxleType::I32)));
    let e = ctx.with_unsafe(|ctx| cast(ctx, &src, &to_ty, sp()));
    let HirExprKind::Cast(c) = e.kind else {
        panic!("expected a Cast node inside unsafe");
    };
    assert_eq!(c.kind, CastKind::Reinterpret);
}

/// `p as i64` (pointer → integer) classifies as `Reinterpret`, and the
/// round-trip `i64 → ptr` does too — the explicit pointer-arithmetic
/// seam. `i32 as ptr` must NOT classify (would truncate an address on
/// a 64-bit host).
#[test]
fn ptr_to_i64_roundtrip_is_reinterpret() {
    let mut ctx = LowerCtx::new();
    use crate::hir_builder::types::resolve_type;
    let ptr = resolve_type(
        &mut ctx,
        &AxleType::Pointer(Some(Box::new(AxleType::I32))),
        sp(),
    );
    // ptr → i64
    assert_eq!(
        CastKind::between(&ptr, &HirType::I64),
        Some(CastKind::Reinterpret),
        "ptr as i64 must be a Reinterpret"
    );
    // i64 → ptr
    assert_eq!(
        CastKind::between(&HirType::I64, &ptr),
        Some(CastKind::Reinterpret),
        "i64 as ptr must be a Reinterpret"
    );
    // i32 → ptr must NOT classify — only i64 is the accepted int side.
    assert_eq!(
        CastKind::between(&HirType::I32, &ptr),
        None,
        "i32 as ptr must be rejected (would truncate an address)"
    );
}

/// `undefinedVar is Animal` must not cascade either — the source
/// miss is the only diagnostic and the node stays `Bool`-typed.
#[test]
fn test_type_check_errored_source_does_not_cascade() {
    let mut ctx = LowerCtx::new();
    ctx.naming.ids.insert_type("Animal".into(), TypeId::new(0));
    let bad = Expression::new(
        ExpressionKind::Identifier("undefinedVar".into()),
        sp(),
        NodeId::new(0),
    );
    let ty = AxleType::Named {
        name: "Animal".into(),
        generic_args: vec![],
    };
    let e = type_check(&mut ctx, &bad, &ty, sp());
    assert_eq!(e.ty, HirType::Bool);
    assert_eq!(
        ctx.errors.len(),
        1,
        "errored type-check source must not cascade, got {:?}",
        ctx.errors
    );
}
