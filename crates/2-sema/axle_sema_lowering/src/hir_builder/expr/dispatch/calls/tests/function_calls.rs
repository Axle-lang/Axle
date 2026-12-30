//! `f(args)` lowering: resolution and the errors for a bad callee.

use super::*;

#[test]
fn function_call_with_two_args_resolves_known_function() {
    let mut ctx = LowerCtx::new();
    // Pre-register "f" so the callee resolves.
    ctx.naming
        .ids
        .insert_function("f".into(), FunctionId::new(0));
    let callee = Expression::new(ExpressionKind::Identifier("f".into()), sp(), NodeId::new(0));
    let e = function_call(&mut ctx, &callee, &[int(1), int(2)], &[], sp());
    let HirExprKind::Call(c) = e.kind else {
        panic!("expected Call node");
    };
    assert!(matches!(c.target, HirCallTarget::Function(id) if id == FunctionId::new(0)));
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
    let e = function_call(&mut ctx, &callee, &[int(1)], &[], sp());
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
    let e = function_call(&mut ctx, &int(1), &[], &[], sp());
    assert!(matches!(e.kind, HirExprKind::Error));
    assert_eq!(ctx.errors.len(), 1);
}
