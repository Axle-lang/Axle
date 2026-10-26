//! Handle-class verbs: `Shared`, `Weak` and task methods.

use super::*;

fn declare_owned_x(ctx: &mut LowerCtx, payload: HirType) {
    use axle_hir::LocalId;

    use crate::hir_builder::scope::{Symbol, SymbolKind};

    ctx.fn_ctx.scope.declare(
        "x".into(),
        Symbol {
            kind: SymbolKind::Local(LocalId::new(0)),
            ty: HirType::HeapOwned(Box::new(payload)),
            mutability: Mutability::Mutable,
        },
    );
}

/// `Shared::wrap(own_t)` lowers to a `ShareOwned` node typed
/// `Shared<T>` (`HeapShared`). The single-arg arity is the contract.
#[test]
fn shared_wrap_returns_heapshared() {
    let mut ctx = LowerCtx::new();
    let class = ctx.program.push_type(HirTypeDef::Class {
        name: "Point".into(),
        base: None,
        traits: Vec::new(),
        fields: Vec::new(),
        methods: Vec::new(),
        type_params: Vec::new(),
        type_args: Vec::new(),
        template_id: None,
        span: sp(),
        facts: Default::default(),
    });
    declare_owned_x(&mut ctx, HirType::User(class));
    let arg = Expression::new(ExpressionKind::Identifier("x".into()), sp(), NodeId::new(0));
    let call = shared_call::shared_transition_call(&mut ctx, "wrap", &[arg], sp())
        .expect("Shared::wrap must lower to an intrinsic");
    assert!(matches!(call.kind, HirExprKind::ShareOwned(_)));
    assert_eq!(call.ty, HirType::HeapShared(Box::new(HirType::User(class))));
    assert!(
        ctx.errors.is_empty(),
        "a class payload is accepted: {:?}",
        ctx.errors
    );
}

/// A payload with no class has no fields to copy behind the refcount header,
/// so `Shared::wrap` refuses it at the call and lowers to a recovery node.
#[test]
fn shared_wrap_of_a_primitive_payload_is_refused() {
    let mut ctx = LowerCtx::new();
    declare_owned_x(&mut ctx, HirType::I32);
    let arg = Expression::new(ExpressionKind::Identifier("x".into()), sp(), NodeId::new(0));
    let call = shared_call::shared_transition_call(&mut ctx, "wrap", &[arg], sp())
        .expect("Shared::wrap lowers to a recovery node on a refused payload");
    assert!(matches!(call.kind, HirExprKind::Error));
    let codes: Vec<ErrorCode> = ctx.errors.iter().map(|e| e.code).collect();
    assert_eq!(codes, vec![ErrorCode::E0039]);
}

/// `Shared::wrap()` with the wrong argument count is an arity error —
/// the intrinsic still returns a recovery node so lowering continues.
#[test]
fn shared_wrap_arity_error() {
    let mut ctx = LowerCtx::new();
    let call = shared_call::shared_transition_call(&mut ctx, "wrap", &[], sp())
        .expect("Shared::wrap must lower (to a recovery node) even on arity error");
    assert!(matches!(call.kind, HirExprKind::Error));
    assert!(
        !ctx.errors.is_empty(),
        "Shared::wrap() with 0 args must emit an arity diagnostic"
    );
}

/// `Weak::upgrade(weak_t)` lowers to `UpgradeWeak` typed
/// `Nullable<Shared<T>>` — the payload may have been reclaimed.
#[test]
fn weak_upgrade_returns_nullable_shared() {
    use axle_hir::{HirType, LocalId};

    use crate::hir_builder::scope::{Symbol, SymbolKind};

    let mut ctx = LowerCtx::new();
    // `w : Weak<i32>` (HeapWeak).
    ctx.fn_ctx.scope.declare(
        "w".into(),
        Symbol {
            kind: SymbolKind::Local(LocalId::new(0)),
            ty: HirType::HeapWeak(Box::new(HirType::I32)),
            mutability: Mutability::Mutable,
        },
    );
    let arg = Expression::new(ExpressionKind::Identifier("w".into()), sp(), NodeId::new(0));
    let call = weak_call::weak_transition_call(&mut ctx, "upgrade", &[arg], sp())
        .expect("Weak::upgrade must lower to an intrinsic");
    assert!(matches!(call.kind, HirExprKind::UpgradeWeak(_)));
    assert_eq!(
        call.ty,
        HirType::Nullable(Box::new(HirType::HeapShared(Box::new(HirType::I32))))
    );
}

/// `.join()` is not a `Future` verb: a future is consumed with `await`, and a
/// blocking join names `Thread`. The diagnostic must say both, so a user who
/// reached for the wrong verb is redirected rather than left guessing.
#[test]
fn concurrency_join_on_future_is_the_wrong_verb() {
    use axle_hir::{HirExpr, HirNodeId, HirType};

    let mut ctx = LowerCtx::new();
    let receiver = HirExpr::new(
        HirNodeId::new(0),
        sp(),
        HirType::Future(Box::new(HirType::I32)),
        HirExprKind::Error,
    );
    let e = task_methods::concurrency_method_call(&mut ctx, receiver, "join", &[], sp());
    assert!(matches!(e.kind, HirExprKind::Error));
    let codes: Vec<_> = ctx.errors.iter().map(|d| d.code).collect();
    assert!(
        codes.contains(&ErrorCode::E0719),
        "join on a Future must be E0719 (the wrong consumption verb), got {:?}",
        codes
    );
}

/// `.isAlive()` is a `Future` method — the non-consuming liveness peek. It
/// lowers to `HandleIsAlive` typed `Bool`, over the untouched handle, and
/// raises nothing.
#[test]
fn concurrency_is_alive_on_future_is_a_peek() {
    use axle_hir::{HirExpr, HirNodeId, HirType};

    let mut ctx = LowerCtx::new();
    let receiver = HirExpr::new(
        HirNodeId::new(0),
        sp(),
        HirType::Future(Box::new(HirType::I32)),
        HirExprKind::Error,
    );
    let e = task_methods::concurrency_method_call(&mut ctx, receiver, "isAlive", &[], sp());
    assert!(matches!(e.kind, HirExprKind::HandleIsAlive(_)));
    assert_eq!(e.ty, HirType::Bool);
    assert!(
        ctx.errors.is_empty(),
        "isAlive is a Future method and must not diagnose: {:?}",
        ctx.errors
    );
}
