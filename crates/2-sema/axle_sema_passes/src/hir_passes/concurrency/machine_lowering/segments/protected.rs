//! Cutting a `try` whose body waits: the arms of its body share one `try` inside
//! the dispatch, so each resume enters the scope again and a raise in any of them
//! reaches the handlers.
//!
//! ```text
//! if (__state == 0) { …; __state = 1; }
//! else if (1 <= __state && __state <= 3) {
//!     try { if (__state == 1) … else if (__state == 2) … else … }
//!     catch e : E { __state = 4; …handler… }
//! }
//! else if (__state == 4) { …what follows the try… }
//! ```
//!
//! The handlers are the ones written, once each, and the raising node's own
//! cleanups run ahead of them as they do in any body. A suspension's `return`
//! crosses the `try` freely: nothing runs at the exit of one without a `finally`.
//!
//! Entry: a `try` with a wait in its body and none in a handler. Exit: a
//! [`ProtectedArms`] over the arms the body was cut into.

use std::ops::Range;

use axle_diagnostics::Span;

use axle_hir::stmt::{HirCatchClause, HirStmt, HirTryCatchStmt};

use crate::hir_passes::concurrency::machine_lowering::extract::stmt_contains_await;

use super::{Exit, Segmenter};

/// The arms one `try` covers, and what catches a raise in any of them.
pub(super) struct ProtectedArms {
    pub(super) arms: Range<usize>,
    pub(super) catches: Vec<HirCatchClause>,
    pub(super) span: Span,
}

impl Segmenter<'_> {
    /// Cut `protected` from arm `cur`; answers the arm of what follows it.
    pub(super) fn lower_try(
        &mut self,
        mut protected: HirTryCatchStmt,
        span: Span,
        cur: usize,
    ) -> usize {
        let after = self.new_arm();
        let entry = self.new_arm();
        self.go_to(cur, entry);
        self.lower_stmts(protected.try_block.stmts, entry, Exit::Transition(after));
        let arms = entry..self.arms.len();
        for handler in &mut protected.catches {
            let store = self.state_store_at(after);
            handler.body.stmts.insert(0, store);
        }
        self.record_edge(entry, after);
        self.protected.push(ProtectedArms {
            arms,
            catches: protected.catches,
            span,
        });
        after
    }
}

/// Whether a wait of `protected` can be cut. A handler owns the exception it
/// caught until its last statement, which a wait inside it would put in another
/// arm; a `finally` would run at each suspension.
pub(super) fn is_cuttable(protected: &HirTryCatchStmt) -> bool {
    let waits = |stmts: &[HirStmt]| stmts.iter().any(stmt_contains_await);
    protected.finally_block.is_none() && protected.catches.iter().all(|c| !waits(&c.body.stmts))
}

#[cfg(test)]
#[allow(clippy::wildcard_enum_match_arm)]
mod tests {
    use axle_hir_core::naming::{self, MACHINE_STATE_FIELD_INDEX};
    use axle_hir_core::verdict::SpawnRuntime;

    use axle_hir::expr::{HirExpr, HirExprKind, HirLValue};
    use axle_hir::program::HirProgram;
    use axle_hir::stmt::{HirBlock, HirStmtKind};
    use axle_hir::visitor::{walk_hir_block, walk_hir_expr, walk_hir_stmt, HirVisit};

    use super::*;
    use crate::tests::{analyze_code, user_fn};

    const PRELUDE: &str = "exception Boom {}\n\
        fn risky(n : i32) : i32 ! Boom { sleep(1); if (n == 2) { throw Boom(); } return n; }\n";

    /// A program whose `main` spawns `probe`, written as `body`.
    fn spawning(body: &str) -> HirProgram {
        let source = format!(
            "{PRELUDE}fn probe(n : i32) : i32 {{ {body} }}\n\
             fn main() : i32 {{ return await spawn probe(1); }}"
        );
        analyze_code(&source).expect("the fixture compiles")
    }

    /// Every `try` of the machine of `probe`, an outer one first.
    fn tries(program: &HirProgram) -> Vec<HirTryCatchStmt> {
        struct Tries(Vec<HirTryCatchStmt>);
        impl HirVisit for Tries {
            fn visit_stmt(&mut self, stmt: &HirStmt) {
                if let HirStmtKind::TryCatch(tc) = &stmt.kind {
                    self.0.push(tc.clone());
                }
                walk_hir_stmt(self, stmt);
            }
        }
        let mut found = Tries(Vec::new());
        let machine = user_fn(program, &naming::machine_clone_name("probe"));
        walk_hir_block(&mut found, &machine.body);
        found.0
    }

    /// Whether `main` launches `probe` on no stack.
    fn needs_no_stack(program: &HirProgram) -> bool {
        struct Launch(Option<SpawnRuntime>);
        impl HirVisit for Launch {
            fn visit_expr(&mut self, expr: &HirExpr) {
                if let HirExprKind::Spawn(spawn) = &expr.kind {
                    self.0 = Some(spawn.runtime);
                }
                walk_hir_expr(self, expr);
            }
        }
        let mut launch = Launch(None);
        walk_hir_block(&mut launch, &user_fn(program, "main").body);
        launch.0 == Some(SpawnRuntime::Coroutine)
    }

    /// Whether `block` is one chain of `if (__state …)`.
    fn is_a_dispatch(block: &HirBlock) -> bool {
        matches!(&block.stmts[..], [only] if matches!(only.kind, HirStmtKind::If(_)))
    }

    /// Whether `handler` starts by moving the machine past the `try`.
    fn moves_on_first(handler: &HirCatchClause) -> bool {
        let Some(HirStmtKind::Expression(first)) = handler.body.stmts.first().map(|s| &s.kind)
        else {
            return false;
        };
        matches!(&first.kind, HirExprKind::Assign(store)
            if matches!(store.target, HirLValue::Field { index: MACHINE_STATE_FIELD_INDEX, .. })
                && matches!(store.value.kind, HirExprKind::IntLiteral(_)))
    }

    #[test]
    fn test_protected_a_wait_in_a_try_needs_no_stack() {
        for body in [
            "try { return risky(n); } catch e : Boom { return 9; }",
            "var r : i32 = 0; try { r = risky(n) + risky(n); } catch e : Boom { r = 9; } return r;",
            "if (n > 0) { try { return risky(n); } catch e : Boom { return 9; } } return 0;",
            "for (i of 0..n) { try { risky(i); } catch e : Boom { break; } } return n;",
            "try { for (i of 0..n) { risky(i); } } catch e : Boom { return 9; } return n;",
        ] {
            assert!(needs_no_stack(&spawning(body)), "{body}");
        }
    }

    /// Three waits make four arms, all under the one `try` that was written.
    #[test]
    fn test_protected_the_arms_of_a_body_share_one_try() {
        let program = spawning(
            "var r : i32 = 0;
            try { r = risky(n); r = r + risky(n); r = r + risky(n); }
            catch e : Boom { r = 9; }
            return r;",
        );
        let tries = tries(&program);
        assert_eq!(tries.len(), 1);
        assert_eq!(tries[0].catches.len(), 1);
        assert!(is_a_dispatch(&tries[0].try_block));
    }

    /// The inner `try` sits in the outer one's body, each with its own handler.
    #[test]
    fn test_protected_a_try_in_a_try_stays_inside_it() {
        let program = spawning(
            "var r : i32 = 0;
            try {
                r = risky(n);
                try { r = r + risky(n); } catch e : Boom { r = 5; }
            } catch e : Boom { r = 9; }
            return r;",
        );
        let tries = tries(&program);
        assert_eq!(tries.len(), 2);
        assert!(tries.iter().all(|tc| tc.catches.len() == 1));
        assert!(tries.iter().all(|tc| is_a_dispatch(&tc.try_block)));
        assert!(needs_no_stack(&program));
    }

    #[test]
    fn test_protected_two_tries_in_a_row_stay_apart() {
        let program = spawning(
            "var r : i32 = 0;
            try { r = risky(n); } catch e : Boom { r = 1; }
            try { r = r + risky(n); } catch e : Boom { r = 2; }
            return r;",
        );
        assert_eq!(tries(&program).len(), 2);
        assert!(needs_no_stack(&program));
    }

    /// The store comes first, so a `return` or a jump of the handler overrides
    /// it.
    #[test]
    fn test_protected_every_handler_moves_past_the_try_first() {
        let program = spawning(
            "try { return risky(n); }
            catch e : Boom { return 9; }
            catch e : RuntimeException { }
            return 0;",
        );
        let tries = tries(&program);
        assert_eq!(tries[0].catches.len(), 2);
        assert!(tries[0].catches.iter().all(moves_on_first));
    }

    /// A handler's last statement releases what it caught, so a wait there is
    /// left where it was written.
    #[test]
    fn test_protected_a_handler_that_waits_keeps_a_stack() {
        let program = spawning("try { return risky(n); } catch e : Boom { sleep(1); return 9; }");
        assert!(!needs_no_stack(&program));
        assert!(!is_a_dispatch(&tries(&program)[0].try_block));
    }

    #[test]
    fn test_protected_a_try_that_does_not_wait_is_left_as_written() {
        let program = spawning(
            "var r : i32 = 0;
            try { r = n; if (n == 2) { throw Boom(); } } catch e : Boom { r = 9; }
            sleep(1);
            return r;",
        );
        let tries = tries(&program);
        assert_eq!(tries.len(), 1);
        assert!(!tries[0].catches.iter().any(moves_on_first));
        assert!(needs_no_stack(&program));
    }
}
