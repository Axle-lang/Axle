//! `f(args)` and `obj.method(args)`.
//!
//! Both lower to `HirExprKind::Call` with a `HirCallTarget` tag. The
//! targets require real resolvers (top-level function index,
//! class → method map), which aren't populated yet — MVP uses
//! placeholder `FunctionId(0)` / `MethodId(0)` / `TypeId(0)`. The
//! callee subtree is still walked so arguments lower correctly; a
//! follow-up session will replace the placeholders with true lookups
//! once the tables exist on `HirProgram`.

use super::super::builtins;
use super::super::ctx::SemaCtx;
use super::convert_expression;
use axle_ast::{Expression as AstExpression, ExpressionKind};
use axle_common::Span;
use axle_hir::{FunctionId, HirCallTarget, HirExpr, HirExprKind, HirType, MethodId, TypeId};

pub fn function_call(
    ctx: &mut SemaCtx,
    callee: &AstExpression,
    args: &[AstExpression],
    span: Span,
) -> HirExpr {
    // Priority for resolving a callee named `name`:
    //   1. Builtin (print, println, exit, sleep, now) — wins first
    //      because user programs can't shadow them.
    //   2. User function (top-level or method mangled).
    //   3. Otherwise fall back to `FunctionId(0)` so the tree is
    //      still well-formed; the legacy passes still catch the
    //      real "unknown function" diagnostic.
    let target = match &callee.kind {
        ExpressionKind::Identifier(name) => {
            if let Some(id) = builtins::lookup(name) {
                HirCallTarget::Builtin(id)
            } else if let Some(id) = ctx.functions_by_name.get(name).copied() {
                HirCallTarget::Function(id)
            } else {
                HirCallTarget::Function(FunctionId::new(0))
            }
        }
        _ => {
            let _ = convert_expression(ctx, callee);
            HirCallTarget::Function(FunctionId::new(0))
        }
    };
    let hir_args = args.iter().map(|a| convert_expression(ctx, a)).collect();
    HirExpr::new(
        ctx.alloc_hir_node_id(),
        span,
        HirType::Unit,
        HirExprKind::Call {
            target,
            args: hir_args,
        },
    )
}

pub fn method_call(
    ctx: &mut SemaCtx,
    object: &AstExpression,
    _method: &str,
    args: &[AstExpression],
    span: Span,
) -> HirExpr {
    // Walk the receiver; the actual (class_id, method_id) pair is a
    // placeholder for now.
    let receiver = convert_expression(ctx, object);
    let mut hir_args = Vec::with_capacity(args.len() + 1);
    hir_args.push(receiver);
    for a in args {
        hir_args.push(convert_expression(ctx, a));
    }
    HirExpr::new(
        ctx.alloc_hir_node_id(),
        span,
        HirType::Unit,
        HirExprKind::Call {
            target: HirCallTarget::Method {
                class: TypeId::new(0),
                method: MethodId::new(0),
            },
            args: hir_args,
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
    fn function_call_with_two_args() {
        let mut ctx = SemaCtx::new();
        let callee = Expression::new(
            ExpressionKind::Identifier("f".into()),
            sp(),
            NodeId::new(0),
        );
        let e = function_call(&mut ctx, &callee, &[int(1), int(2)], sp());
        let HirExprKind::Call { target, args } = e.kind else {
            panic!();
        };
        assert!(matches!(target, HirCallTarget::Function(id) if id.0 == 0));
        assert_eq!(args.len(), 2);
    }

    #[test]
    fn method_call_prepends_receiver() {
        let mut ctx = SemaCtx::new();
        let e = method_call(&mut ctx, &int(1), "inc", &[int(2)], sp());
        let HirExprKind::Call { target, args } = e.kind else {
            panic!();
        };
        assert!(matches!(target, HirCallTarget::Method { .. }));
        // receiver + 1 arg.
        assert_eq!(args.len(), 2);
    }
}
