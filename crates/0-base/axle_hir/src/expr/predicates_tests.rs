//! Tests for `HirExpr::waited_handle`: the handle a wait reads, one level down, and
//! nothing for an expression that does not wait.

use axle_diagnostics::Span;
use axle_hir_core::ids::{FunctionId, HirNodeId, LocalId};
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::SpawnRuntime;

use crate::expr::{
    CallEffect, HirAwait, HirAwaitTimeout, HirCallExpr, HirCallTarget, HirExpr, HirExprKind,
    HirSpawn, HirWaitOver,
};

const FUTURE: LocalId = LocalId::new(1);
const HANDLE: LocalId = LocalId::new(2);
const DEADLINE: i128 = 500;

fn expr(kind: HirExprKind) -> HirExpr {
    HirExpr::new(HirNodeId::new(0), Span::dummy(), HirType::I64, kind)
}

fn local(id: LocalId) -> HirExpr {
    expr(HirExprKind::Local(id))
}

fn awaited(future: HirExpr) -> HirExpr {
    expr(HirExprKind::Await(HirAwait {
        future: Box::new(future),
        unwind: Default::default(),
    }))
}

fn call() -> HirExpr {
    expr(HirExprKind::Call(HirCallExpr {
        target: HirCallTarget::Function(FunctionId::new(0)),
        args: Vec::new(),
        callee_span: Span::dummy(),
        effect: CallEffect::default(),
    }))
}

fn is_the_local(value: Option<&HirExpr>, id: LocalId) -> bool {
    value.is_some_and(|handle| matches!(handle.kind, HirExprKind::Local(local) if local == id))
}

#[test]
fn test_waited_handle_of_an_await_is_its_future() {
    let value = awaited(local(FUTURE));
    assert!(is_the_local(value.waited_handle(), FUTURE));
}

#[test]
fn test_waited_handle_of_a_timed_await_is_its_future_and_not_the_deadline() {
    let value = expr(HirExprKind::AwaitTimeout(HirAwaitTimeout {
        future: Box::new(local(FUTURE)),
        deadline: Box::new(expr(HirExprKind::IntLiteral(DEADLINE))),
        unwind: Default::default(),
    }));
    assert!(is_the_local(value.waited_handle(), FUTURE));
}

#[test]
fn test_waited_handle_of_a_done_check_is_its_handle() {
    let value = expr(HirExprKind::HandleIsDone(HirWaitOver {
        handle: Box::new(local(HANDLE)),
        deadline: None,
    }));
    assert!(is_the_local(value.waited_handle(), HANDLE));
}

#[test]
fn test_waited_handle_of_an_alive_check_is_its_handle() {
    let value = expr(HirExprKind::HandleIsAlive(Box::new(local(HANDLE))));
    assert!(is_the_local(value.waited_handle(), HANDLE));
}

/// Only the outer wait names a handle: the future it waits on is a value of its own.
#[test]
fn test_waited_handle_of_a_wait_on_a_wait_is_the_inner_wait() {
    let value = awaited(awaited(local(FUTURE)));
    let inner = value
        .waited_handle()
        .expect("the outer wait names its future");
    assert!(matches!(inner.kind, HirExprKind::Await(_)));
}

#[test]
fn test_waited_handle_of_a_call_is_none() {
    assert!(call().waited_handle().is_none());
}

/// A launch hands out a handle; it does not wait on one.
#[test]
fn test_waited_handle_of_a_spawn_is_none() {
    let spawned = expr(HirExprKind::Spawn(HirSpawn::launch(
        Box::new(call()),
        SpawnRuntime::Task,
    )));
    assert!(spawned.waited_handle().is_none());
}

#[test]
fn test_waited_handle_of_a_plain_local_is_none() {
    assert!(local(FUTURE).waited_handle().is_none());
}
