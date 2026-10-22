//! `throw`, `try/catch`, `try(resources)` — exception-related
//! statements.
//!
//! `throw` is a one-to-one wrapper. `try/catch` walks the try body
//! plus each catch clause; each clause allocates a fresh `LocalId`
//! for the exception variable and registers it in the catch body's
//! scope. `try(resources)` is a desugar into plain `let` + `defer`,
//! so nothing downstream needs a node for it.

use axle_ast::{
    AxleType, Block as AstBlock, CatchClause, Expression as AstExpression, ExpressionKind,
    Mutability, ResourceDecl, Statement as AstStatement, StatementKind, VariableDecl,
};
use axle_common::lang::exception_name;
use axle_common::NodeId;
use axle_diagnostics::Span;
use axle_hir::naming::CLOSEABLE_RELEASE_METHOD;
use axle_hir::{HirCatchClause, HirExpr, HirStmt, HirStmtKind, HirType};

use super::block;
use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr::mem::allocation::new_expr;
use crate::hir_builder::scope::{Symbol, SymbolKind};
use crate::hir_builder::types::resolve_type;
use crate::hir_builder::{expr, stdlib_class};

pub(crate) fn throw(ctx: &mut LowerCtx, value: &AstExpression, span: Span) -> HirStmt {
    // Flip the program-wide exception flag so codegen's `main_prologue::emit_class_registry`
    // knows the throwable-class table is queried at runtime; without it every binary pays the
    // class-registration prologue though pure compute programs never throw.
    ctx.program.record_uses_exceptions();
    let v = lower_thrown(ctx, value);
    // `throw` only makes sense for a throwable object — a pointer, which the `__axle_throw`
    // runtime stub requires. Reject non-pointer throws here so compilation stops on the source
    // line; `Error`-typed operands skip the check, the inner expression already diagnosed.
    if !matches!(v.ty, HirType::Error) && !v.ty.is_pointer_like() {
        let found = ctx.pretty_type(&v.ty);
        ctx.err(SemanticError::throw_not_throwable(&found, v.span));
    }
    let thrown_class = v.ty.peel_class_id();
    HirStmt::new(
        HirStmtKind::Throw(axle_hir::HirThrowStmt {
            value: v,
            thrown_class,
            // `drop_insertion` decides this, once the drop plan says who owns what.
            value_owned: false,
        }),
        span,
    )
}

/// Lower the thrown expression. The canonical form is `throw X(args)`:
/// in throw position a call to an exception class name **constructs**
/// and throws it — a redundant `new` is rejected. `throw e` /
/// `throw makeError()` (an existing value or a function result) lower
/// normally.
fn lower_thrown(ctx: &mut LowerCtx, value: &AstExpression) -> HirExpr {
    match &value.kind {
        ExpressionKind::New { class_name, .. } => {
            ctx.err(SemanticError::throw_new_redundant(class_name, value.span));
            // Recover by lowering as if the `new` weren't there.
            expr::convert_expression(ctx, value)
        }
        ExpressionKind::FunctionCall {
            callee,
            args,
            generic_args,
        } => {
            if let ExpressionKind::Identifier(name) = &callee.kind {
                if is_constructible_type(ctx, name) {
                    // A stdlib class named nowhere else in the unit is not
                    // materialised yet: `!` clauses resolve before any body, so a
                    // throwable on the signature is already in, while one caught
                    // locally reaches this as the first mention of its name, and
                    // `new_expr` needs the type registered first. The name
                    // resolved through the metadata above, so this completes that
                    // lookup rather than guessing — a name the metadata does not
                    // know never reaches here, and it is idempotent for one
                    // already synthesised.
                    if ctx.naming.ids.lookup_type(name).is_none() {
                        let _ = stdlib_class::synthesize(ctx, name, value.span);
                    }
                    return new_expr(ctx, name, args, generic_args, false, value.span);
                }
            }
            expr::convert_expression(ctx, value)
        }
        _ => expr::convert_expression(ctx, value),
    }
}

/// `true` when `name` is a declared type (a user class — including a
/// an `exception` — struct, or enum) or a synthesisable stdlib
/// class, i.e. a constructor target rather than a function. A function
/// and a type never share a name, so this cleanly separates
/// `throw X(args)` (construct) from `throw f(args)` (call the function).
fn is_constructible_type(ctx: &LowerCtx, name: &str) -> bool {
    ctx.naming.ids.lookup_type(name).is_some()
        || ctx.stdlib_meta.find_class_any_module(name).is_some()
}

pub(crate) fn try_catch(
    ctx: &mut LowerCtx,
    try_block: &AstBlock,
    catches: &[CatchClause],
    finally: Option<&AstBlock>,
    span: Span,
) -> HirStmt {
    // See `throw` for the rationale — try/catch is the consumer side
    // of the exception class registry, same gate.
    ctx.program.record_uses_exceptions();
    let try_hir = block::convert(ctx, try_block);
    let hir_catches = catches.iter().map(|c| lower_catch(ctx, c)).collect();
    // The finally block is a scoped block like the try block —
    // `block::convert` pushes its own scope frame, so finally-local
    // bindings stay confined to it and are not visible after.
    let finally_block = finally.map(|fb| block::convert(ctx, fb));
    HirStmt::new(
        HirStmtKind::TryCatch(axle_hir::HirTryCatchStmt {
            try_block: try_hir,
            catches: hir_catches,
            finally_block,
            rethrow: Default::default(),
        }),
        span,
    )
}

/// Desugar `try (r : T = init; …) { body }` into the resource bindings, one
/// `defer r.close()` per resource, and the body — all in one block.
///
/// This is the shape a program writes by hand (`let f = open(); defer
/// f.close(); …`), so nothing downstream needs a node for try-with-resources:
/// `drop_insertion` splices each deferred close at every exit of the block, on
/// the throw path as well as the normal one. The closes run in reverse
/// declaration order — LIFO among the entries of one frame — and a resource
/// whose own initialiser throws still has the resources bound before it closed,
/// because each `defer` is registered before the next binding.
///
/// A `catch` / `finally` tail guards that same block, so the releases run
/// before the first matching catch and before the `finally` — the order a Java
/// `try (…) { … } catch (…) { … }` has.
pub(crate) fn try_resources(
    ctx: &mut LowerCtx,
    resources: &[ResourceDecl],
    body: &AstBlock,
    catches: &[CatchClause],
    finally_block: Option<&AstBlock>,
    span: Span,
) -> HirStmt {
    let guarded = guarded_block(resources, body);
    if catches.is_empty() && finally_block.is_none() {
        return HirStmt::new(HirStmtKind::Block(block::convert(ctx, &guarded)), span);
    }
    try_catch(ctx, &guarded, catches, finally_block, span)
}

/// The resources and the guarded body as one AST block — the region a `catch`
/// or a `finally` on the same `try` covers.
///
/// Each resource contributes its binding and then its close, in that order, so
/// a resource whose own initialiser throws has the ones declared before it
/// closed and does not close itself.
fn guarded_block(resources: &[ResourceDecl], body: &AstBlock) -> AstBlock {
    let mut statements = Vec::with_capacity(resources.len() * 2 + body.statements.len());
    for r in resources {
        statements.push(resource_binding(r));
        statements.push(resource_close(r));
    }
    statements.extend(body.statements.iter().cloned());
    AstBlock::new(statements, body.span)
}

/// `let r : T = init;` — the resource's binding. An immutable local, matching
/// the `let f = open();` a program writes before its own `defer f.close();`,
/// so the release is the only thing that touches the binding.
fn resource_binding(r: &ResourceDecl) -> AstStatement {
    AstStatement::new(
        StatementKind::VariableDecl(VariableDecl {
            name: r.name.clone(),
            var_type: Some(r.resource_type.clone()),
            initializer: Some(r.initializer.clone()),
            mutability: Mutability::Immutable,
            span: r.span,
        }),
        r.span,
        NodeId::synthetic(),
    )
}

/// `defer r.close();` — the release. The method name is the trait's own
/// ([`CLOSEABLE_RELEASE_METHOD`]), so the spelling the desugar emits is the one
/// the resource's contract declares.
fn resource_close(r: &ResourceDecl) -> AstStatement {
    let receiver = AstExpression::new(
        ExpressionKind::Identifier(r.name.clone()),
        r.span,
        NodeId::synthetic(),
    );
    let call = AstExpression::new(
        ExpressionKind::MethodCall {
            object: Box::new(receiver),
            method: CLOSEABLE_RELEASE_METHOD.to_string(),
            method_span: r.span,
            args: Vec::new(),
            generic_args: Vec::new(),
        },
        r.span,
        NodeId::synthetic(),
    );
    let inner = AstStatement::new(StatementKind::Expression(call), r.span, NodeId::synthetic());
    AstStatement::new(
        StatementKind::Defer(Box::new(inner)),
        r.span,
        NodeId::synthetic(),
    )
}

fn lower_catch(ctx: &mut LowerCtx, c: &CatchClause) -> HirCatchClause {
    let exception_types: Vec<axle_hir::HirType> = c
        .exception_types
        .iter()
        .map(|t| resolve_type(ctx, t, c.span))
        .collect();
    // The bound variable's type: the single caught type, or — for a
    // multi-catch `X | Y` — the common `Exception` base (the only
    // fields/methods guaranteed across every union member). Precise
    // least-upper-bound is a future refinement.
    let exc_ty = if exception_types.len() == 1 {
        exception_types[0].clone()
    } else {
        resolve_type(
            ctx,
            &AxleType::Named {
                name: exception_name::BASE.to_string(),
                generic_args: vec![],
                is_dyn: false,
            },
            c.span,
        )
    };
    let local = ctx.alloc_local_id();
    // Push onto `current_locals` so the function's HirFunction.locals list carries the catch
    // binding — codegen reads that list to emit the alloca slot the catch handler stores the
    // unwound exception pointer into. Without it the bound name resolves in scope but has no
    // backing storage at codegen time, so a read of the caught variable addresses an undeclared slot.
    ctx.push_local(local, &c.variable_name, exc_ty.clone(), c.span);
    let body = ctx.with_scope(|ctx| {
        ctx.fn_ctx.scope.declare(
            c.variable_name.clone(),
            Symbol {
                kind: SymbolKind::Local(local),
                ty: exc_ty.clone(),
                mutability: Mutability::Mutable,
            },
        );
        block::convert(ctx, &c.body)
    });
    // Sema decides ownership of the caught exception object: codegen frees it
    // at the handler's scope exit only when the binding does not escape the
    // handler (never aliased into storage outliving the catch). A binding that
    // may escape leaves the object unfreed — a leak, never a dangling alias.
    let binding_owned = !axle_hir::value_escapes_block(&body, local);
    HirCatchClause {
        exception_types,
        variable: local,
        variable_name: c.variable_name.clone(),
        body,
        span: c.span,
        frame_field: None,
        binding_owned,
    }
}

#[cfg(test)]
mod tests {
    use axle_ast::expression::{Expression, ExpressionKind};
    use axle_ast::types::AxleType;
    use axle_common::NodeId;

    use super::*;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    #[test]
    fn throw_wraps_expression() {
        // `throw 1` still builds a HIR node — we don't stop compilation
        // — but sema records a type-mismatch diagnostic (see
        // `throw_primitive_emits_diagnostic`).
        let mut ctx = LowerCtx::new();
        let v = Expression::new(ExpressionKind::IntLiteral(1), sp(), NodeId::new(0));
        let s = throw(&mut ctx, &v, sp());
        assert!(matches!(s.kind, HirStmtKind::Throw(_)));
    }

    /// A non-pointer-like throw operand must produce a sema
    /// diagnostic rather than crashing codegen.
    #[test]
    fn throw_primitive_emits_diagnostic() {
        let mut ctx = LowerCtx::new();
        let v = Expression::new(ExpressionKind::IntLiteral(1), sp(), NodeId::new(0));
        let _ = throw(&mut ctx, &v, sp());
        assert_eq!(ctx.errors.len(), 1);
        assert!(
            ctx.errors[0].message.contains("throwable"),
            "expected throwable-object error, got: {}",
            ctx.errors[0].message
        );
    }

    #[test]
    fn try_catch_binds_exception_in_catch_body_only() {
        let mut ctx = LowerCtx::new();
        let catch = CatchClause {
            exception_types: vec![AxleType::Named {
                name: "Error".into(),
                generic_args: vec![],
                is_dyn: false,
            }],
            variable_name: "e".into(),
            body: AstBlock::empty(sp()),
            span: sp(),
        };
        let s = try_catch(&mut ctx, &AstBlock::empty(sp()), &[catch], None, sp());
        let HirStmtKind::TryCatch(axle_hir::HirTryCatchStmt { catches, .. }) = s.kind else {
            panic!();
        };
        assert_eq!(catches.len(), 1);
        assert_eq!(catches[0].variable_name, "e");
        // Outside the clause, `e` must not be visible.
        assert!(ctx.fn_ctx.scope.lookup("e").is_none());
    }

    #[test]
    fn try_catch_lowers_finally_block_when_present() {
        let mut ctx = LowerCtx::new();
        let catch = CatchClause {
            exception_types: vec![AxleType::Named {
                name: "Error".into(),
                generic_args: vec![],
                is_dyn: false,
            }],
            variable_name: "e".into(),
            body: AstBlock::empty(sp()),
            span: sp(),
        };
        let finally = AstBlock::empty(sp());
        let s = try_catch(
            &mut ctx,
            &AstBlock::empty(sp()),
            &[catch],
            Some(&finally),
            sp(),
        );
        let HirStmtKind::TryCatch(axle_hir::HirTryCatchStmt { finally_block, .. }) = s.kind else {
            panic!("expected a try-catch statement");
        };
        assert!(
            finally_block.is_some(),
            "a present `finally` block must be lowered onto the HIR"
        );
    }

    #[test]
    fn try_catch_without_finally_leaves_field_none() {
        let mut ctx = LowerCtx::new();
        let s = try_catch(&mut ctx, &AstBlock::empty(sp()), &[], None, sp());
        let HirStmtKind::TryCatch(axle_hir::HirTryCatchStmt { finally_block, .. }) = s.kind else {
            panic!("expected a try-catch statement");
        };
        assert!(finally_block.is_none(), "absent `finally` stays `None`");
    }

    #[test]
    fn try_resources_desugars_binding_and_close_into_one_block() {
        let mut ctx = LowerCtx::new();
        let r = ResourceDecl {
            name: "f".into(),
            resource_type: AxleType::I32,
            initializer: Expression::new(ExpressionKind::IntLiteral(0), sp(), NodeId::new(0)),
            span: sp(),
        };
        let s = try_resources(&mut ctx, &[r], &AstBlock::empty(sp()), &[], None, sp());
        let HirStmtKind::Block(block) = s.kind else {
            panic!("try-with-resources must desugar to a block");
        };
        assert!(
            matches!(
                block.stmts.first().map(|s| &s.kind),
                Some(HirStmtKind::VariableDecl(_))
            ),
            "the resource binding comes first"
        );
        assert!(
            block
                .stmts
                .iter()
                .any(|s| matches!(s.kind, HirStmtKind::Defer(_))),
            "the close is a `defer` in the same block, so it fires at the block's exit"
        );
        // The binding is confined to the desugared block.
        assert!(ctx.fn_ctx.scope.lookup("f").is_none());
    }

    /// `try_resources` must push and pop a `bounds_scope` frame
    /// around its body. Without it, range constraints inferred
    /// inside the body would leak into the enclosing scope
    /// (asymmetry vs `block` / `if` / `while` / `for_loop` /
    /// `for_of`).
    #[test]
    fn try_resources_preserves_bounds_scope_depth() {
        let mut ctx = LowerCtx::new();
        let depth_before = ctx.fn_ctx.bounds_scope.frame_count();
        let r = ResourceDecl {
            name: "f".into(),
            resource_type: AxleType::I32,
            initializer: Expression::new(ExpressionKind::IntLiteral(0), sp(), NodeId::new(0)),
            span: sp(),
        };
        let _ = try_resources(&mut ctx, &[r], &AstBlock::empty(sp()), &[], None, sp());
        let depth_after = ctx.fn_ctx.bounds_scope.frame_count();
        assert_eq!(
            depth_before, depth_after,
            "bounds_scope frame count must be balanced across try_resources"
        );
    }
}
