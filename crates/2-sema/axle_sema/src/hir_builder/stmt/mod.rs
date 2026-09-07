//! AST statement → HIR statement conversion dispatcher.
//!
//! Every `StatementKind` variant routes to a dedicated thematic
//! module. Statement shapes the language forbids inside a block —
//! a nested type / `let` / `use` / `impl` declaration — route to
//! [`error_placeholder`], which produces
//! `HirStmtKind::Expression(HirExpr::Error)` so the surrounding
//! block can still be walked after the diagnostic.

use super::{ctx, function};

pub mod block;
pub mod destructure;
pub mod exceptions;
pub mod if_stmt;
pub mod loops;
pub mod misc;
pub mod release_slot;
pub mod return_stmt;
pub mod var_decl;

use super::ctx::LowerCtx;
use super::expr;
use super::passes::reject_reserved_fn_name;
use axle_ast::{Statement as AstStatement, StatementKind};
use axle_hir::{HirExpr, HirStmt, HirStmtKind, HirType};

/// Convert one AST statement into the HIR statements it becomes.
///
/// All but one shape becomes exactly one, and [`convert_statement`] is the
/// direct route for those. A destructuring binding
/// (`let (a, b) = e;`) is the exception: it lowers to the initialiser's
/// temporary plus one binding per name, which only a position that lowers a
/// *list* can receive. Every such position goes through here.
pub(crate) fn convert_statement_seq(ctx: &mut LowerCtx, stmt: &AstStatement) -> Vec<HirStmt> {
    match &stmt.kind {
        StatementKind::Destructure(d) => destructure::lower(ctx, d),
        _ => vec![convert_statement(ctx, stmt)],
    }
}

/// Convert an AST statement to its HIR counterpart.
pub(crate) fn convert_statement(ctx: &mut LowerCtx, stmt: &AstStatement) -> HirStmt {
    match &stmt.kind {
        StatementKind::VariableDecl(decl) => var_decl::check(ctx, decl, stmt.span),

        // A destructuring binding becomes several HIR statements, so it is
        // intercepted by [`convert_statement_seq`] wherever a *list* of
        // statements is lowered. The one single-statement position a
        // statement can reach — the body of a `defer` — is refused by the
        // parser, so this arm is the shape-is-forbidden-here route rather
        // than a lowering.
        StatementKind::Destructure(_) => error_placeholder(ctx, stmt),

        StatementKind::Expression(e) => {
            // `releaseSlot(arr, i)` lowers to a `ReclaimSlot`, which has no
            // value — recognised ahead of the ordinary path so it never becomes
            // a call to a function that does not exist.
            if let Some(release) = release_slot::try_release_slot(ctx, e, stmt.span) {
                return release;
            }
            let hir = expr::convert_expression(ctx, e);
            HirStmt::new(HirStmtKind::Expression(hir), stmt.span)
        }

        StatementKind::Return(opt) => return_stmt::check(ctx, opt.as_ref(), stmt.span),

        StatementKind::Break => HirStmt::new(HirStmtKind::Break, stmt.span),
        StatementKind::Continue => HirStmt::new(HirStmtKind::Continue, stmt.span),

        StatementKind::Block(b) => {
            let hb = block::convert(ctx, b);
            HirStmt::new(HirStmtKind::Block(hb), stmt.span)
        }

        // `unsafe { … }` lowers to an ordinary block — the marker's
        // only effect is sema-side: while its body is lowered the
        // `unsafe` depth is raised so the raw-pointer gates accept
        // `ptr<T>` deref / `i64 ↔ ptr` casts. Codegen never sees the
        // distinction (CONV-001: sema decides, codegen reads).
        StatementKind::Unsafe(b) => {
            let hb = ctx.with_unsafe(|ctx| block::convert(ctx, b));
            HirStmt::new(HirStmtKind::Block(hb), stmt.span)
        }

        StatementKind::If {
            condition,
            then_block,
            else_block,
            else_if,
        } => if_stmt::check(
            ctx,
            condition,
            then_block,
            else_block.as_ref(),
            else_if.as_deref(),
            stmt.span,
        ),

        StatementKind::While {
            condition,
            body,
            vectorize_hint,
        } => loops::while_stmt(ctx, condition, body, *vectorize_hint, stmt.span),
        StatementKind::DoWhile {
            body,
            condition,
            vectorize_hint,
        } => loops::do_while(ctx, body, condition, *vectorize_hint, stmt.span),
        StatementKind::ForLoop {
            init,
            condition,
            update,
            body,
            vectorize_hint,
        } => loops::for_loop(
            ctx,
            init.as_deref(),
            condition.as_ref(),
            update.as_ref(),
            body,
            *vectorize_hint,
            stmt.span,
        ),
        StatementKind::ForOf {
            pattern,
            iterable,
            body,
            vectorize_hint,
        } => loops::for_of(ctx, pattern, iterable, body, *vectorize_hint, stmt.span),

        StatementKind::Throw(e) => exceptions::throw(ctx, e, stmt.span),
        StatementKind::TryCatch {
            try_block,
            catches,
            finally_block,
        } => exceptions::try_catch(ctx, try_block, catches, finally_block.as_ref(), stmt.span),
        StatementKind::TryResources { resources, body } => {
            exceptions::try_resources(ctx, resources, body, stmt.span)
        }

        StatementKind::Synchronized { lock, body } => {
            misc::synchronized(ctx, lock.as_deref(), body, stmt.span)
        }
        StatementKind::Defer(inner) => misc::defer(ctx, inner, stmt.span),
        StatementKind::Free(e) => misc::free(ctx, e, stmt.span),
        StatementKind::SuperCall { args } => misc::super_call(ctx, args, stmt.span),

        // Nested declaration — `fn ...` inside a block is lowered
        // into a fresh top-level `HirFunction`, registered in
        // `functions_by_name` so subsequent calls resolve, and
        // represented at the nest point by a `NestedItem(Function)`
        // marker. Nested types (class / struct / enum / trait /
        // alias) and nested `let` / `use` are not part of the
        // language surface; reaching them here means the parser let
        // through something the language forbids, so we emit an
        // error placeholder.
        StatementKind::Declaration(decl) => match &decl.kind {
            axle_ast::DeclarationKind::Function(f) => lower_nested_function(ctx, f, stmt.span),
            axle_ast::DeclarationKind::Class(_)
            | axle_ast::DeclarationKind::Struct(_)
            | axle_ast::DeclarationKind::Enum(_)
            | axle_ast::DeclarationKind::Trait(_)
            | axle_ast::DeclarationKind::TypeAlias(_)
            | axle_ast::DeclarationKind::Variable(_)
            | axle_ast::DeclarationKind::Use(_) => error_placeholder(ctx, stmt),
        },
    }
}

/// Lower a nested `fn` declaration. The parent's scope + locals +
/// per-function id counters are snapshotted via the
/// [`super::ctx::LowerFnCtx`] RAII guard, the nested function is
/// built in a fresh context (via [`super::function::convert`] which
/// calls [`LowerCtx::begin_function`] internally), pushed onto
/// `program.functions`, then the parent's state is auto-restored
/// when the guard goes out of scope.
///
/// Limitation: the nested body has no access to the parent's
/// locals / parameters (no closure captures yet). A bare identifier
/// referring to an outer local therefore surfaces as `E0002`, which
/// is correct — true closures are a separate feature.
fn lower_nested_function(
    ctx: &mut LowerCtx,
    fdecl: &axle_ast::FunctionDecl,
    span: axle_diagnostics::Span,
) -> HirStmt {
    // A nested `fn` is registered by name like a top-level one, and a name a
    // call never resolves to it is refused the same way.
    reject_reserved_fn_name(ctx, &fdecl.name, span);
    let mut nested = ctx::LowerFnCtx::new(ctx);
    let hf = function::convert(&mut nested, fdecl, &[], span);
    let fid = nested.program.push_function(hf);
    // `insert_function` is last-wins: a nested `fn` sharing a name with a
    // top-level `fn` overwrites the top-level entry in `functions_by_name`,
    // so bare-name resolution of that name becomes declaration-order
    // dependent within the crate. Accepted for an MVP without lexical
    // function scoping — the collision is rare and the nested body is the
    // more-local intent — rather than routed through `try_insert_function`
    // + a diagnostic. Full lexical scoping of function symbols is a
    // follow-up.
    nested.naming.ids.insert_function(fdecl.name.clone(), fid);
    // Drop runs here → `restore_function_state` is invoked even if
    // a panic in `convert` unwinds past this point.
    drop(nested);

    HirStmt::new(
        HirStmtKind::NestedItem(axle_hir::NestedItemRef::Function(fid)),
        span,
    )
}

/// Emit a statement whose payload is `HirExpr::Error`. Used for
/// statement shapes the language surface forbids inside a block
/// (nested type / `let` / `use` / `impl` declarations).
pub(super) fn error_placeholder(ctx: &mut LowerCtx, stmt: &AstStatement) -> HirStmt {
    let err = HirExpr::error(ctx.alloc_hir_node_id(), stmt.span, HirType::Unit);
    HirStmt::new(HirStmtKind::Expression(err), stmt.span)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_ast::{Expression, ExpressionKind};
    use axle_common::NodeId;
    use axle_diagnostics::Span;
    use axle_hir::HirExprKind;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn int_stmt(v: i128) -> AstStatement {
        AstStatement::new(
            StatementKind::Expression(Expression::new(
                ExpressionKind::IntLiteral(v),
                sp(),
                NodeId::new(0),
            )),
            sp(),
            NodeId::new(0),
        )
    }

    #[test]
    fn expression_stmt_routes_to_expression_kind() {
        let mut ctx = LowerCtx::new();
        let hir = convert_statement(&mut ctx, &int_stmt(7));
        let HirStmtKind::Expression(e) = hir.kind else {
            panic!("expected Expression");
        };
        assert!(matches!(e.kind, HirExprKind::IntLiteral(7)));
    }

    #[test]
    fn break_continue_are_mapped_directly() {
        let mut ctx = LowerCtx::new();
        let br = AstStatement::new(StatementKind::Break, sp(), NodeId::new(0));
        let co = AstStatement::new(StatementKind::Continue, sp(), NodeId::new(0));
        assert!(matches!(
            convert_statement(&mut ctx, &br).kind,
            HirStmtKind::Break
        ));
        assert!(matches!(
            convert_statement(&mut ctx, &co).kind,
            HirStmtKind::Continue
        ));
    }

    #[test]
    fn nested_let_declaration_lowers_to_error_placeholder() {
        use axle_ast::declaration::{Declaration, DeclarationKind, VariableDecl};
        let mut ctx = LowerCtx::new();
        // A nested `let` is one of the decl shapes the language
        // forbids inside a block; it lands on the error placeholder.
        let var = VariableDecl {
            name: "x".into(),
            var_type: None,
            initializer: None,
            mutability: axle_ast::Mutability::Const,
            is_shared: false,
            is_atomic: false,
            is_volatile: false,
            span: sp(),
        };
        let decl = Declaration::new(DeclarationKind::Variable(var), sp(), NodeId::new(0));
        let stmt = AstStatement::new(StatementKind::Declaration(decl), sp(), NodeId::new(0));
        let hir = convert_statement(&mut ctx, &stmt);
        let HirStmtKind::Expression(e) = hir.kind else {
            panic!("expected placeholder Expression");
        };
        assert!(matches!(e.kind, HirExprKind::Error));
    }
}
