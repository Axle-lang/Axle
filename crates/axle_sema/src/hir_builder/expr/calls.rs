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
use crate::error::SemanticError;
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
    //   3. Otherwise emit a diagnostic and return HirExpr::error so
    //      the HIR builder can keep accumulating further errors
    //      without generating corrupted call targets.
    let target = match &callee.kind {
        ExpressionKind::Identifier(name) => {
            if let Some(id) = builtins::lookup(name) {
                HirCallTarget::Builtin(id)
            } else if let Some(id) = ctx.functions_by_name.get(name).copied() {
                HirCallTarget::Function(id)
            } else {
                ctx.err(SemanticError::undefined_variable(name, callee.span));
                for a in args {
                    let _ = convert_expression(ctx, a);
                }
                return HirExpr::error(ctx.alloc_hir_node_id(), span, HirType::Unit);
            }
        }
        _ => {
            let _ = convert_expression(ctx, callee);
            ctx.err(SemanticError::callee_not_callable(callee.span));
            for a in args {
                let _ = convert_expression(ctx, a);
            }
            return HirExpr::error(ctx.alloc_hir_node_id(), span, HirType::Unit);
        }
    };
    let hir_args = args.iter().map(|a| convert_expression(ctx, a)).collect();
    let ty = resolve_return_type(ctx, &target);
    HirExpr::new(
        ctx.alloc_hir_node_id(),
        span,
        ty,
        HirExprKind::Call {
            target,
            args: hir_args,
        },
    )
}

/// Best-effort lookup of a call's return type.
///
/// For a `Function(id)` target we read `program.functions[id]`
/// directly. This works as long as the callee has already been
/// lowered — i.e. in program order it sits before the call site.
/// Forward references (calling a function declared later) still
/// land on `Unit`; sharpening those is a later pass that
/// precomputes signatures.
fn resolve_return_type(ctx: &SemaCtx, target: &HirCallTarget) -> HirType {
    match target {
        HirCallTarget::Function(id) => ctx
            .program
            .functions
            .get(id.0 as usize)
            .map(|f| f.return_type.clone())
            .unwrap_or(HirType::Unit),
        HirCallTarget::Method { method: _, class: _ } => HirType::Unit,
        HirCallTarget::Builtin(_) => HirType::Unit,
        HirCallTarget::Constructor(ty_id) => HirType::User(*ty_id),
        HirCallTarget::Lambda(_) => HirType::Unit,
        HirCallTarget::Import(_) => HirType::Unit,
    }
}

pub fn method_call(
    ctx: &mut SemaCtx,
    object: &AstExpression,
    method: &str,
    args: &[AstExpression],
    span: Span,
) -> HirExpr {
    let receiver = convert_expression(ctx, object);
    // Peel the receiver type to a concrete `User(TypeId)` so we can
    // look up the method table for that class. Anything else — a
    // primitive, array, lambda, unknown — falls back to the
    // placeholder (class=0, method=0). Codegen will emit a dispatch
    // error that matches the legacy behaviour.
    // Look up the method on the receiver's concrete class, then
    // walk the `extends` chain if the class didn't declare it
    // locally — so `derived.handle()` calls `Base::handle` when
    // the derived class inherits without overriding (audit §5.1 +
    // inherited_method sample).
    let resolution =
        super::access::receiver_type_id(&receiver.ty).and_then(|id| resolve_method(ctx, id, method));
    let (class, method_id, fn_id) = match resolution {
        Some(r) => r,
        None => {
            let recv_ty = format!("{:?}", receiver.ty);
            ctx.err(SemanticError::method_not_found(&recv_ty, method, span));
            for a in args {
                let _ = convert_expression(ctx, a);
            }
            return HirExpr::error(ctx.alloc_hir_node_id(), span, HirType::Unit);
        }
    };
    let ty = ctx
        .program
        .functions
        .get(fn_id.0 as usize)
        .map(|f| f.return_type.clone())
        .unwrap_or(HirType::Unit);
    let mut hir_args = Vec::with_capacity(args.len() + 1);
    hir_args.push(receiver);
    for a in args {
        hir_args.push(convert_expression(ctx, a));
    }
    HirExpr::new(
        ctx.alloc_hir_node_id(),
        span,
        ty,
        HirExprKind::Call {
            target: HirCallTarget::Method { class, method: method_id },
            args: hir_args,
        },
    )
}

/// Look up a method on `class`, falling through to its base
/// classes if not declared locally. Returns the `(defining_class,
/// MethodId, FunctionId)` triple the codegen expects. Walking the
/// chain here (rather than copying base methods into derived
/// tables at registration time) keeps class_def order-independent:
/// a derived class can be declared before its base and still
/// resolve its inherited methods.
fn resolve_method(
    ctx: &SemaCtx,
    class: TypeId,
    method: &str,
) -> Option<(TypeId, MethodId, FunctionId)> {
    if let Some(entry) = ctx
        .method_tables
        .get(&class)
        .and_then(|m| m.get(method))
    {
        return Some((class, entry.method, entry.function));
    }
    // No local entry — recurse into the base class if any.
    let base = ctx.program.types.iter().find_map(|(id, def)| {
        if *id == class {
            if let axle_hir::HirTypeDef::Class { base, .. } = def {
                return *base;
            }
        }
        None
    })?;
    resolve_method(ctx, base, method)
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
    fn function_call_with_two_args_resolves_known_function() {
        let mut ctx = SemaCtx::new();
        // Pre-register "f" so the callee resolves.
        ctx.functions_by_name.insert("f".into(), axle_hir::FunctionId::new(0));
        let callee = Expression::new(
            ExpressionKind::Identifier("f".into()),
            sp(),
            NodeId::new(0),
        );
        let e = function_call(&mut ctx, &callee, &[int(1), int(2)], sp());
        let HirExprKind::Call { target, args } = e.kind else {
            panic!("expected Call node");
        };
        assert!(matches!(target, HirCallTarget::Function(id) if id.0 == 0));
        assert_eq!(args.len(), 2);
        assert!(ctx.errors.is_empty(), "no errors for a known function");
    }

    #[test]
    fn function_call_emits_error_for_unknown_function() {
        let mut ctx = SemaCtx::new();
        let callee = Expression::new(
            ExpressionKind::Identifier("ghost".into()),
            sp(),
            NodeId::new(0),
        );
        let e = function_call(&mut ctx, &callee, &[int(1)], sp());
        assert!(matches!(e.kind, HirExprKind::Error), "must return error node");
        assert_eq!(ctx.errors.len(), 1, "one error emitted");
    }

    #[test]
    fn function_call_emits_error_for_non_identifier_callee() {
        let mut ctx = SemaCtx::new();
        // An integer literal is not a callable expression.
        let e = function_call(&mut ctx, &int(1), &[], sp());
        assert!(matches!(e.kind, HirExprKind::Error));
        assert_eq!(ctx.errors.len(), 1);
    }

    #[test]
    fn method_call_emits_error_when_receiver_has_no_method() {
        let mut ctx = SemaCtx::new();
        // Receiver is i32 — no method table → error.
        let e = method_call(&mut ctx, &int(1), "inc", &[int(2)], sp());
        assert!(matches!(e.kind, HirExprKind::Error));
        assert_eq!(ctx.errors.len(), 1);
    }

    #[test]
    fn method_call_resolves_class_and_method_from_tables() {
        use super::super::super::ctx::MethodEntry;
        use super::super::super::scope::{Symbol, SymbolKind};
        use axle_hir::{HirType, LocalId};
        let mut ctx = SemaCtx::new();
        let counter_id = TypeId::new(5);
        let mut table = std::collections::HashMap::new();
        table.insert(
            "inc".to_string(),
            MethodEntry {
                method: MethodId::new(1),
                function: FunctionId::new(9),
            },
        );
        ctx.method_tables.insert(counter_id, table);
        // Receiver `c: Counter`.
        ctx.scope.declare(
            "c".into(),
            Symbol {
                kind: SymbolKind::Local(LocalId::new(0)),
                ty: HirType::User(counter_id),
            },
        );
        let recv = Expression::new(
            ExpressionKind::Identifier("c".into()),
            sp(),
            NodeId::new(0),
        );
        let e = method_call(&mut ctx, &recv, "inc", &[], sp());
        let HirExprKind::Call { target, .. } = e.kind else {
            panic!();
        };
        let HirCallTarget::Method { class, method } = target else {
            panic!("expected Method target");
        };
        assert_eq!(class, counter_id);
        assert_eq!(method, MethodId::new(1));
    }
}
