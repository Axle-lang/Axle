//! `throw`, `try/catch`, `try(resources)` — exception-related
//! statements.
//!
//! `throw` constructs the exception when its operand is a call to a
//! class name, and refuses an operand that is not a throwable object.
//! `try/catch` walks the try body plus each catch clause; each clause
//! allocates a fresh `LocalId` for the exception variable and registers
//! it in the catch body's scope. `try(resources)` is a desugar into
//! plain `let` + `defer`, so nothing downstream needs a node for it.

use axle_common::lang::exception_name;
use axle_common::NodeId;
use axle_diagnostics::Span;
use axle_hir_core::naming::CLOSEABLE_RELEASE_METHOD;
use axle_hir_core::ty::HirType;

use axle_ast::declaration::{Mutability, VariableDecl};
use axle_ast::expression::{Expression as AstExpression, ExpressionKind};
use axle_ast::statement::{
    Block as AstBlock, CatchClause, ResourceDecl, Statement as AstStatement, StatementKind,
};
use axle_ast::types::AxleType;
use axle_hir::expr::HirExpr;
use axle_hir::stmt::{HirBlock, HirCatchClause, HirStmt, HirStmtKind, HirTryCatchStmt};

use super::block;
use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr::mem::allocation::{new_expr, AllocShape};
use crate::hir_builder::scope::{Symbol, SymbolKind};
use crate::hir_builder::types::resolve_type;
use crate::hir_builder::{expr, stdlib_class};

/// Lower `throw value;`.
///
/// The operand must be a throwable object — a pointer, which the
/// `__axle_throw` runtime stub requires — so anything else is refused here, on
/// the source line. An `Error`-typed operand is exempt: the inner expression
/// already diagnosed it. Whether the statement owns the thrown value is
/// `drop_insertion`'s decision, taken once the drop plan says who owns what;
/// the node leaves here unowned.
///
/// Flips the program-wide exception flag so codegen's
/// `main_prologue::emit_class_registry` knows the throwable-class table is
/// queried at runtime; without it every binary pays the class-registration
/// prologue though pure compute programs never throw. [`try_catch`], the
/// consumer side of the registry, flips it too.
pub(crate) fn throw(ctx: &mut LowerCtx, value: &AstExpression, span: Span) -> HirStmt {
    ctx.program.record_uses_exceptions();
    let v = lower_thrown(ctx, value);
    if !matches!(v.ty, HirType::Error) && !v.ty.is_pointer_like() {
        let found = ctx.pretty_type(&v.ty);
        ctx.err(SemanticError::throw_not_throwable(&found, v.span));
    }
    let thrown_class = v.ty.peel_class_id();
    HirStmt::new(
        HirStmtKind::Throw(axle_hir::stmt::HirThrowStmt {
            value: v,
            thrown_class,
            value_owned: false,
            withheld: Vec::new(),
        }),
        span,
    )
}

/// Lower the thrown expression. The canonical form is `throw X(args)`:
/// in throw position a call to an exception class name **constructs**
/// and throws it. A redundant `new` is rejected, then lowered as if it
/// were absent. `throw e` / `throw makeError()` (an existing value or a
/// function result) lower normally.
///
/// A throwable caught locally can be the first mention of its name, and
/// [`new_expr`] needs the type registered. The name resolved through the
/// stdlib metadata, so synthesising the class completes that lookup; it
/// is idempotent for one already synthesised.
fn lower_thrown(ctx: &mut LowerCtx, value: &AstExpression) -> HirExpr {
    match &value.kind {
        ExpressionKind::New { class_name, .. } => {
            ctx.err(SemanticError::throw_new_redundant(class_name, value.span));
            expr::convert_expression(ctx, value)
        }
        ExpressionKind::FunctionCall {
            callee,
            args,
            generic_args,
        } => {
            if let ExpressionKind::Identifier(name) = &callee.kind {
                if is_constructible_type(ctx, name) {
                    if ctx.naming.ids.lookup_type(name).is_none() {
                        let _ = stdlib_class::synthesize(ctx, name, value.span);
                    }
                    return new_expr(ctx, name, args, generic_args, AllocShape::Heap, value.span);
                }
            }
            expr::convert_expression(ctx, value)
        }
        _ => expr::convert_expression(ctx, value),
    }
}

/// `true` when `name` is a declared type (a user class — including an
/// `exception` — struct, or enum) or a synthesisable stdlib
/// class, i.e. a constructor target rather than a function. A function
/// and a type never share a name, so this cleanly separates
/// `throw X(args)` (construct) from `throw f(args)` (call the function).
fn is_constructible_type(ctx: &LowerCtx, name: &str) -> bool {
    ctx.naming.ids.lookup_type(name).is_some()
        || ctx.stdlib_meta.find_class_any_module(name).is_some()
}

/// Lower `try { … } catch … finally { … }`.
///
/// A site with both a `catch` and a `finally` becomes two: `try { try { … }
/// catch … } finally { … }`. The `finally` then guards its handlers exactly as
/// it guards the body, and whatever crosses it reads one shape.
///
/// Flips the exception flag for the reason [`throw`] gives. The `finally`
/// block is a scoped block like the try block: `block::convert` pushes its own
/// frame, so its bindings stay confined to it.
pub(crate) fn try_catch(
    ctx: &mut LowerCtx,
    try_block: &AstBlock,
    catches: &[CatchClause],
    finally: Option<&AstBlock>,
    span: Span,
) -> HirStmt {
    ctx.program.record_uses_exceptions();
    let try_hir = block::convert_as_statement(ctx, try_block);
    let hir_catches = catches.iter().map(|c| lower_catch(ctx, c)).collect();
    let finally_block = finally.map(|fb| block::convert_as_statement(ctx, fb));
    let site = |try_block, catches, finally_block| {
        HirStmt::new(
            HirStmtKind::TryCatch(HirTryCatchStmt {
                try_block,
                catches,
                finally_block,
                rethrow: Default::default(),
            }),
            span,
        )
    };
    match (catches.is_empty(), finally_block) {
        (false, Some(finally)) => {
            let handled = site(try_hir, hir_catches, None);
            let guarded = HirBlock::new(vec![handled], span);
            site(guarded, Vec::new(), Some(finally))
        }
        (true, finally) | (false, finally @ None) => site(try_hir, hir_catches, finally),
    }
}

/// Desugar `try (r : T = init; …) { body }` into the resource bindings, one
/// `defer r.close()` per resource, and the body — all in one block.
///
/// This is the shape a program writes by hand (`let f = open(); defer
/// f.close(); …`), so nothing downstream needs a node for try-with-resources:
/// `drop_insertion` splices each deferred close at every exit of the block, on
/// the throw path as well as the normal one.
///
/// The closes run in reverse declaration order — LIFO among the entries of one
/// frame — and a resource whose own initialiser throws still has the resources
/// bound before it closed, because each `defer` is registered before the next
/// binding.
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
        let guarded_hir = block::convert_as_statement(ctx, &guarded);
        return HirStmt::new(HirStmtKind::Block(guarded_hir), span);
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

/// Lower one `catch` clause, binding the caught exception in the handler's
/// scope only.
///
/// - **Type of the binding**: the single caught type, or for a multi-catch
///   `X | Y` the common `Exception` base — the only fields and methods every
///   member guarantees.
/// - **Storage**: the binding joins the function's locals, the list codegen
///   reads to emit the slot the handler stores the unwound exception pointer
///   into. Declared in scope alone, the name would resolve and have no slot.
/// - **Ownership**: the handler owns the exception object, and codegen frees
///   it at the handler's exit, only when the binding does not escape the
///   handler. One that may escape is left unfreed — a leak, never a dangling
///   alias.
fn lower_catch(ctx: &mut LowerCtx, c: &CatchClause) -> HirCatchClause {
    let exception_types: Vec<HirType> = c
        .exception_types
        .iter()
        .map(|t| resolve_type(ctx, t, c.span))
        .collect();
    let bound_type = if exception_types.len() == 1 {
        exception_types[0].clone()
    } else {
        resolve_type(
            ctx,
            &AxleType::Named {
                name: exception_name::BASE.to_string(),
                generic_args: vec![],
            },
            c.span,
        )
    };
    ctx.refuse_parameter_name(&c.variable_name, c.span);
    let local = ctx.alloc_local_id();
    ctx.push_local(local, &c.variable_name, bound_type.clone(), c.span);
    let body = ctx.with_scope(|ctx| {
        ctx.fn_ctx.scope.declare(
            c.variable_name.clone(),
            Symbol {
                kind: SymbolKind::Local(local),
                ty: bound_type.clone(),
                mutability: Mutability::Mutable,
            },
        );
        block::convert_as_statement(ctx, &c.body)
    });
    let binding_owned = !axle_hir::query::value_escapes_block(&body, local);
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
    use axle_hir::program::HirProgram;

    use super::*;
    use crate::error::ErrorCode;
    use crate::tests::{analyze_code_recovering, user_fn};

    const HANDLE_WITH_CLOSE: &str = "class Handle {\n    pub(file) id : i32;\n\n    constructor(i : i32) {\n        self.id = i;\n    }\n\n    pub fn close(self) : void { }\n}\n";
    const HANDLE_WITHOUT_CLOSE: &str = "class Handle {\n    pub(file) id : i32;\n\n    constructor(i : i32) {\n        self.id = i;\n    }\n}\n";
    const EMPTY_ARMS: &str =
        "exception ErrA {}\nfn main() : void { try { } catch e : ErrA { } finally { } }\n";

    fn sp() -> Span {
        Span::new(0, 1)
    }

    /// The literal `1`, an operand no `throw` accepts.
    fn integer_one() -> AstExpression {
        AstExpression::new(ExpressionKind::IntLiteral(1), sp(), NodeId::new(0))
    }

    /// The error codes a refused program carries.
    fn refused_with(source: &str) -> Vec<ErrorCode> {
        analyze_code_recovering(source)
            .1
            .iter()
            .map(|e| e.code)
            .collect()
    }

    /// A `try (h : Handle = new Handle(1))` over a `Handle` declared by `handle`.
    fn resource_program(handle: &str) -> String {
        format!(
            "{handle}\nfn main() : void {{\n    try (h : Handle = new Handle(1)) {{\n        println(h.id);\n    }}\n}}\n"
        )
    }

    fn resource(name: &str) -> ResourceDecl {
        ResourceDecl {
            name: name.into(),
            resource_type: AxleType::I32,
            initializer: AstExpression::new(ExpressionKind::IntLiteral(0), sp(), NodeId::new(0)),
            span: sp(),
        }
    }

    /// `catch e : Error { }`, the clause the lowering tests wrap around empty
    /// bodies.
    fn catch_of_error() -> CatchClause {
        CatchClause {
            exception_types: vec![AxleType::Named {
                name: "Error".into(),
                generic_args: vec![],
            }],
            variable_name: "e".into(),
            body: AstBlock::empty(sp()),
            span: sp(),
        }
    }

    /// The lowered program of the empty-arms fixture, which must be accepted.
    fn empty_arms_program() -> HirProgram {
        let (program, errors) = analyze_code_recovering(EMPTY_ARMS);
        assert!(errors.is_empty(), "{errors:?}");
        program
    }

    /// The first statement of the named function's body.
    fn first_statement<'a>(program: &'a HirProgram, function: &str) -> &'a HirStmt {
        let Some(first) = user_fn(program, function).body.stmts.first() else {
            panic!("`{function}` has no statement");
        };
        first
    }

    /// In throw position a call to an exception class already constructs and throws,
    /// so the `new` is refused rather than silently dropped.
    #[test]
    fn test_throw_new_of_an_exception_class_is_refused_e0001() {
        assert!(
            refused_with("exception MyError {}\nfn main() : void { throw new MyError(1); }\n")
                .contains(&ErrorCode::E0001)
        );
    }

    /// A throw operand that is not a heap object has no class to carry, so it is
    /// refused at the throw site.
    #[test]
    fn test_throw_of_an_integer_is_refused_e0001() {
        assert!(refused_with("fn main() : void { throw 1; }\n").contains(&ErrorCode::E0001));
    }

    /// The desugared release is `r.close()`, so a resource type with no `close`
    /// method is refused at that call.
    #[test]
    fn test_try_resource_type_without_close_is_refused_e0015() {
        assert!(refused_with(&resource_program(HANDLE_WITHOUT_CLOSE)).contains(&ErrorCode::E0015));
    }

    #[test]
    fn test_try_resource_type_with_close_is_accepted() {
        let codes = refused_with(&resource_program(HANDLE_WITH_CLOSE));
        assert!(!codes.contains(&ErrorCode::E0015), "{codes:?}");
    }

    /// The resource binding is an ordinary `let`: the body may read it and may not
    /// rebind it, because the deferred `close()` must name the object acquired.
    #[test]
    fn test_try_resource_binding_rebound_in_the_body_is_refused_e0004() {
        let source = format!(
            "{HANDLE_WITH_CLOSE}\nfn main() : void {{\n    try (h : Handle = new Handle(1)) {{\n        h = new Handle(2);\n    }}\n}}\n"
        );
        assert!(refused_with(&source).contains(&ErrorCode::E0004));
    }

    /// Every member of a multi-catch must derive from `Exception`; a plain class in the
    /// union is refused.
    #[test]
    fn test_multi_catch_with_a_non_exception_member_is_refused_e0001() {
        let source = "exception ErrA {}\n\nclass Plain {\n    v: i32,\n    constructor(v: i32) {\n        self.v = v;\n    }\n}\n\nfn main() : i32 {\n    try {\n        throw ErrA(\"Msg\");\n    } catch e : ErrA | Plain {\n        return 1;\n    }\n    return 0;\n}\n";
        assert!(refused_with(source).contains(&ErrorCode::E0001));
    }

    #[test]
    fn test_multi_catch_of_two_exception_classes_is_accepted() {
        let codes = refused_with(
            "exception ErrA {}\nexception ErrB {}\nfn main() : void { try { } catch e : ErrA | ErrB { } }\n",
        );
        assert!(!codes.contains(&ErrorCode::E0001), "{codes:?}");
    }

    /// The `try … catch` a `try … finally` guards.
    fn handled_under_finally(guarded: &HirTryCatchStmt) -> &HirTryCatchStmt {
        match guarded.try_block.stmts.as_slice() {
            [HirStmt {
                kind: HirStmtKind::TryCatch(handled),
                ..
            }] => handled,
            other => panic!("expected one guarded try, got {other:?}"),
        }
    }

    /// Empty arms still lower every part: one catch clause carrying its bound name,
    /// and a finally block present although it holds nothing.
    #[test]
    fn test_try_catch_finally_with_empty_arms_lowers_each_part() {
        let program = empty_arms_program();
        let HirStmtKind::TryCatch(guarded) = &first_statement(&program, "main").kind else {
            panic!("expected a try statement");
        };
        assert!(
            guarded.finally_block.is_some(),
            "an empty finally is still a block"
        );
        let handled = handled_under_finally(guarded);
        assert_eq!(handled.catches.len(), 1);
        assert_eq!(handled.catches[0].variable_name, "e");
    }

    /// A caught exception that never leaves its handler is owned by that handler, so
    /// the handler's scope exit is what releases it.
    #[test]
    fn test_catch_binding_that_does_not_escape_is_owned_by_the_handler() {
        let program = empty_arms_program();
        let HirStmtKind::TryCatch(guarded) = &first_statement(&program, "main").kind else {
            panic!("expected a try statement");
        };
        let handled = handled_under_finally(guarded);
        assert!(
            handled.catches.first().is_some_and(|c| c.binding_owned),
            "a binding no statement carries out of the handler is owned"
        );
    }

    /// With a `catch` on it, a try-with-resources puts the binding inside the try, so
    /// the catch covers the acquisition as well as the body.
    #[test]
    fn test_try_resources_with_a_catch_places_the_binding_inside_the_try() {
        let mut ctx = LowerCtx::new();
        let catch = catch_of_error();
        let s = try_resources(
            &mut ctx,
            &[resource("f")],
            &AstBlock::empty(sp()),
            &[catch],
            None,
            sp(),
        );
        let HirStmtKind::TryCatch(stmt) = s.kind else {
            panic!("a try-with-resources with a catch must lower to a try");
        };
        assert!(
            matches!(
                stmt.try_block.stmts.first().map(|s| &s.kind),
                Some(HirStmtKind::VariableDecl(_))
            ),
            "the binding is the first statement of the guarded try body"
        );
    }

    /// Each close is registered before the next binding, so the closes run in the
    /// reverse of acquisition order.
    #[test]
    fn test_try_resources_arms_each_close_before_the_next_binding() {
        let mut ctx = LowerCtx::new();
        let s = try_resources(
            &mut ctx,
            &[resource("a"), resource("b")],
            &AstBlock::empty(sp()),
            &[],
            None,
            sp(),
        );
        let HirStmtKind::Block(block) = s.kind else {
            panic!("a try-with-resources without a catch lowers to a block");
        };
        let shape: Vec<&str> = block
            .stmts
            .iter()
            .map(|s| match &s.kind {
                HirStmtKind::VariableDecl(_) => "let",
                HirStmtKind::Defer(_) => "defer",
                _ => "other",
            })
            .collect();
        assert_eq!(shape, ["let", "defer", "let", "defer"]);
    }

    /// The refusal does not stop lowering: the `Throw` node is still built, so
    /// the rest of the body is checked.
    #[test]
    fn test_throw_of_a_primitive_still_builds_the_node() {
        let mut ctx = LowerCtx::new();
        let s = throw(&mut ctx, &integer_one(), sp());
        assert!(matches!(s.kind, HirStmtKind::Throw(_)));
    }

    /// A non-pointer-like throw operand must produce a sema
    /// diagnostic rather than crashing codegen.
    #[test]
    fn test_throw_of_a_primitive_reports_one_throwable_error() {
        let mut ctx = LowerCtx::new();
        let _ = throw(&mut ctx, &integer_one(), sp());
        assert_eq!(ctx.errors.len(), 1);
        assert!(
            ctx.errors[0].message.contains("exception object"),
            "expected throwable-object error, got: {}",
            ctx.errors[0].message
        );
    }

    #[test]
    fn test_try_catch_binding_is_visible_in_its_handler_only() {
        let mut ctx = LowerCtx::new();
        let catch = catch_of_error();
        let s = try_catch(&mut ctx, &AstBlock::empty(sp()), &[catch], None, sp());
        let HirStmtKind::TryCatch(axle_hir::stmt::HirTryCatchStmt { catches, .. }) = s.kind else {
            panic!();
        };
        assert_eq!(catches.len(), 1);
        assert_eq!(catches[0].variable_name, "e");
        assert!(
            ctx.fn_ctx.scope.lookup("e").is_none(),
            "outside the clause, `e` is not visible"
        );
    }

    #[test]
    fn test_try_catch_with_a_finally_nests_the_catch_inside_the_finally() {
        let mut ctx = LowerCtx::new();
        let catch = catch_of_error();
        let finally = AstBlock::empty(sp());
        let s = try_catch(
            &mut ctx,
            &AstBlock::empty(sp()),
            &[catch],
            Some(&finally),
            sp(),
        );
        let HirStmtKind::TryCatch(guarded) = &s.kind else {
            panic!("expected a try-catch statement");
        };
        assert!(guarded.finally_block.is_some());
        assert!(
            guarded.catches.is_empty(),
            "the `finally` guards the handler, so the handler is inside it"
        );
        let handled = handled_under_finally(guarded);
        assert_eq!(handled.catches.len(), 1);
        assert!(handled.finally_block.is_none());
    }

    #[test]
    fn test_try_catch_without_a_finally_leaves_the_field_empty() {
        let mut ctx = LowerCtx::new();
        let s = try_catch(&mut ctx, &AstBlock::empty(sp()), &[], None, sp());
        let HirStmtKind::TryCatch(axle_hir::stmt::HirTryCatchStmt { finally_block, .. }) = s.kind
        else {
            panic!("expected a try-catch statement");
        };
        assert!(finally_block.is_none(), "absent `finally` stays `None`");
    }

    #[test]
    fn test_try_resources_without_a_catch_desugars_to_one_block() {
        let mut ctx = LowerCtx::new();
        let s = try_resources(
            &mut ctx,
            &[resource("f")],
            &AstBlock::empty(sp()),
            &[],
            None,
            sp(),
        );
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
        assert!(
            ctx.fn_ctx.scope.lookup("f").is_none(),
            "the binding is confined to the desugared block"
        );
    }

    /// `try_resources` must push and pop a `bounds_scope` frame
    /// around its body. Without it, range constraints inferred
    /// inside the body would leak into the enclosing scope
    /// (asymmetry vs `block` / `if` / `while` / `for_loop` /
    /// `for_of`).
    #[test]
    fn test_try_resources_leaves_the_bounds_scope_depth_balanced() {
        let mut ctx = LowerCtx::new();
        let depth_before = ctx.fn_ctx.bounds_scope.frame_count();
        let _ = try_resources(
            &mut ctx,
            &[resource("f")],
            &AstBlock::empty(sp()),
            &[],
            None,
            sp(),
        );
        let depth_after = ctx.fn_ctx.bounds_scope.frame_count();
        assert_eq!(
            depth_before, depth_after,
            "bounds_scope frame count must be balanced across try_resources"
        );
    }
}
