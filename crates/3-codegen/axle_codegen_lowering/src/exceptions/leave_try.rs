//! Leaving a `try` ahead of the rest of an exit.
//!
//! Entry: a `LeaveTry` statement inside the protected body it leaves, holding
//! what the exit still has to run. Exit: the block is terminated by that exit,
//! and the scopes of the `try` are open again for the code after it, which runs
//! on the paths that did not leave.

use axle_hir::stmt::HirBlock;

use super::caught_object::emit_caught_exception_free;
use crate::ctx::cleanup::emit_cleanup;
use crate::ctx::LeftTry;
use crate::error::CodegenError;
use crate::{dispatch_stmt, ProgramCodegen};

/// Release what was entered since the innermost `try` opened, then lower
/// `outside` as code of the construct around it.
pub(crate) fn lower_leave_try(
    cg: &mut ProgramCodegen<'_, '_>,
    outside: &HirBlock,
) -> Result<(), CodegenError> {
    let left = cg.state.scopes.step_out_of_try()?;
    let lowered =
        release_entered_scopes(cg, &left).and_then(|()| dispatch_stmt::lower_block(cg, outside));
    cg.state.scopes.step_back_into_try(left);
    lowered
}

/// The steps every exit runs, in the order `ctx::cleanup::steps` states: a
/// `synchronized` of the body unlocks, then the handlers of the body drop their
/// objects. The `finally` of the `try` so runs without the lock, as it does
/// where the body completes.
fn release_entered_scopes<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
    left: &LeftTry<'ctx>,
) -> Result<(), CodegenError> {
    left.cleanups
        .run_top_down(cg, |cg, cleanup| emit_cleanup(cg, *cleanup))?;
    left.caught_exceptions
        .run_top_down(cg, |cg, owner| emit_caught_exception_free(cg, *owner))
}

#[cfg(test)]
mod tests {
    use axle_common::abi::symbol;
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{FunctionId, HirNodeId};
    use axle_hir_core::ty::HirType;
    use axle_hir_core::verdict::{ErrorMask, MonitorExclusion};

    use axle_hir::expr::{HirCallExpr, HirCallTarget, HirExpr, HirExprKind};
    use axle_hir::program::HirProgram;
    use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind, HirSynchronizedStmt, HirTryCatchStmt};

    use crate::labels;
    use crate::test_support::{
        block_text, compile_errors, fn_from_stmts, function_body, module_ir, position_of,
    };

    /// `cleanup()`, what the exit runs once outside the `try`.
    const CLEANUP: FunctionId = FunctionId::new(0);

    fn sp() -> Span {
        Span::dummy()
    }

    fn stmt(kind: HirStmtKind) -> HirStmt {
        HirStmt::new(kind, sp())
    }

    fn block(stmts: Vec<HirStmt>) -> HirBlock {
        HirBlock::new(stmts, sp())
    }

    fn call_cleanup() -> HirStmt {
        stmt(HirStmtKind::Expression(HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::Unit,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Function(CLEANUP),
                args: vec![],
                callee_span: sp(),
                effect: Default::default(),
            }),
        )))
    }

    /// `leave { cleanup(); return; }`
    fn leave_then_return() -> HirStmt {
        let outside = block(vec![call_cleanup(), stmt(HirStmtKind::Return(None))]);
        stmt(HirStmtKind::LeaveTry(outside))
    }

    fn try_over(body: Vec<HirStmt>) -> HirStmt {
        stmt(HirStmtKind::TryCatch(HirTryCatchStmt {
            try_block: block(body),
            catches: vec![],
            finally_block: None,
            rethrow: Default::default(),
        }))
    }

    fn synchronized_over(body: Vec<HirStmt>) -> HirStmt {
        let lock = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::Ptr(None),
            HirExprKind::NullLiteral,
        );
        stmt(HirStmtKind::Synchronized(HirSynchronizedStmt {
            lock,
            body: block(body),
            exclusion: MonitorExclusion::Observable,
        }))
    }

    /// `fn cleanup() ! E` beside `fn f() { body }`.
    fn program(body: Vec<HirStmt>) -> HirProgram {
        let mut hir = HirProgram::new();
        let returns = vec![stmt(HirStmtKind::Return(None))];
        let mut cleanup = fn_from_stmts("cleanup", HirType::Unit, returns);
        cleanup.set_escapes(ErrorMask::unnamed());
        hir.push_function(cleanup);
        hir.push_function(fn_from_stmts("f", HirType::Unit, body));
        hir
    }

    fn body_of_f(body: Vec<HirStmt>) -> String {
        function_body(&module_ir(&program(body)), "f")
    }

    /// A lock the body took is released before what runs outside, and once: the
    /// `return` in the block does not find it again.
    #[test]
    fn test_lower_leave_try_unlocks_the_body_before_the_block_and_once() {
        let body = body_of_f(vec![try_over(vec![synchronized_over(vec![
            leave_then_return(),
        ])])]);
        let unlock = format!("@{}(", symbol::MUTEX_UNLOCK);
        assert!(
            position_of(&body, &unlock) < position_of(&body, "@cleanup("),
            "the lock goes first — body:\n{body}"
        );
        assert_eq!(body.matches(&unlock).count(), 1, "body:\n{body}");
    }

    /// A lock taken around the `try` is still held while the block runs, and the
    /// `return` in it releases it.
    #[test]
    fn test_lower_leave_try_keeps_the_lock_around_the_try_for_the_return() {
        let body = body_of_f(vec![synchronized_over(vec![try_over(vec![
            leave_then_return(),
        ])])]);
        let unlock = format!("@{}(", symbol::MUTEX_UNLOCK);
        assert!(
            position_of(&body, "@cleanup(") < position_of(&body, &unlock),
            "the block runs under the lock around the try — body:\n{body}"
        );
    }

    /// What the block raises leaves the frame: the `try` it stepped out of does
    /// not receive it.
    #[test]
    fn test_lower_leave_try_sends_a_raise_of_the_block_past_the_try() {
        let body = body_of_f(vec![try_over(vec![leave_then_return()])]);
        let unwind = block_text(&body, labels::LL_POST_CALL_UNWIND);
        assert!(
            !unwind.contains(&format!("label %{}", labels::LL_TRY_DISPATCH)),
            "unwind block:\n{unwind}"
        );
    }

    /// Two nested exits leave two `try`s: a raise of the innermost block leaves
    /// the frame.
    #[test]
    fn test_lower_leave_try_nested_leaves_one_try_each() {
        let twice = stmt(HirStmtKind::LeaveTry(block(vec![leave_then_return()])));
        let body = body_of_f(vec![try_over(vec![try_over(vec![twice])])]);
        let unwind = block_text(&body, labels::LL_POST_CALL_UNWIND);
        assert!(
            !unwind.contains(&format!("label %{}", labels::LL_TRY_DISPATCH)),
            "unwind block:\n{unwind}"
        );
    }

    /// With no `try` to leave, the statement is refused rather than lowered as a
    /// plain block.
    #[test]
    fn test_lower_leave_try_outside_every_try_is_refused() {
        assert!(!compile_errors(&program(vec![leave_then_return()])).is_empty());
    }
}
