//! Unit tests for function and method call lowering.

use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr::dispatch::calls::*;
use axle_ast::{Expression, ExpressionKind, NodeId};
use axle_diagnostics::Span;
use axle_hir::{FunctionId, HirCallTarget, HirExprKind, MethodId, TypeId};

fn sp() -> Span {
    Span::new(0, 1)
}

fn int(v: i64) -> Expression {
    Expression::new(ExpressionKind::IntLiteral(v), sp(), NodeId::new(0))
}

#[test]
fn function_call_with_two_args_resolves_known_function() {
    let mut ctx = LowerCtx::new();
    // Pre-register "f" so the callee resolves.
    ctx.naming
        .ids
        .insert_function("f".into(), axle_hir::FunctionId::new(0));
    let callee = Expression::new(ExpressionKind::Identifier("f".into()), sp(), NodeId::new(0));
    let e = function_call(&mut ctx, &callee, &[int(1), int(2)], sp());
    let HirExprKind::Call(c) = e.kind else {
        panic!("expected Call node");
    };
    assert!(matches!(c.target, HirCallTarget::Function(id) if id.0 == 0));
    assert_eq!(c.args.len(), 2);
    assert!(ctx.errors.is_empty(), "no errors for a known function");
}

#[test]
fn function_call_emits_error_for_unknown_function() {
    let mut ctx = LowerCtx::new();
    let callee = Expression::new(
        ExpressionKind::Identifier("ghost".into()),
        sp(),
        NodeId::new(0),
    );
    let e = function_call(&mut ctx, &callee, &[int(1)], sp());
    assert!(
        matches!(e.kind, HirExprKind::Error),
        "must return error node"
    );
    assert_eq!(ctx.errors.len(), 1, "one error emitted");
}

#[test]
fn function_call_emits_error_for_non_identifier_callee() {
    let mut ctx = LowerCtx::new();
    // An integer literal is not a callable expression.
    let e = function_call(&mut ctx, &int(1), &[], sp());
    assert!(matches!(e.kind, HirExprKind::Error));
    assert_eq!(ctx.errors.len(), 1);
}

#[test]
fn method_call_emits_error_when_receiver_has_no_method() {
    let mut ctx = LowerCtx::new();
    // Receiver is i32 — no method table → error.
    let e = method_call(&mut ctx, &int(1), "inc", sp(), &[int(2)], sp());
    assert!(matches!(e.kind, HirExprKind::Error));
    assert_eq!(ctx.errors.len(), 1);
}

#[test]
fn method_call_resolves_class_and_method_from_tables() {
    use crate::hir_builder::ctx::MethodEntry;
    use crate::hir_builder::scope::{Symbol, SymbolKind};
    use axle_hir::{HirType, LocalId};
    let mut ctx = LowerCtx::new();
    let counter_id = TypeId::new(5);
    let mut table = std::collections::HashMap::new();
    table.insert(
        "inc".to_string(),
        vec![MethodEntry {
            method: MethodId::new(1),
            function: FunctionId::new(9),
        }],
    );
    ctx.naming.sigs.method_tables.insert(counter_id, table);
    // Receiver `c: Counter`.
    ctx.fn_ctx.scope.declare(
        "c".into(),
        Symbol {
            kind: SymbolKind::Local(LocalId::new(0)),
            ty: HirType::User(counter_id),
            mutability: axle_ast::Mutability::Mutable,
        },
    );
    let recv = Expression::new(ExpressionKind::Identifier("c".into()), sp(), NodeId::new(0));
    let e = method_call(&mut ctx, &recv, "inc", sp(), &[], sp());
    let HirExprKind::Call(c) = e.kind else {
        panic!();
    };
    let HirCallTarget::Method { class, method } = c.target else {
        panic!("expected Method target");
    };
    assert_eq!(class, counter_id);
    assert_eq!(method, MethodId::new(1));
}
