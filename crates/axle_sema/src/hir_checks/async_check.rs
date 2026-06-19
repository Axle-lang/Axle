//! Structural gates on `async fn` bodies (and their callers) — the
//! restrictions the MVP coroutine state machine cannot express.
//!
//! Runs as a blocking check (after `DoubleAwait`); the async-lowering
//! transform that rewrites the bodies relies on every rule here
//! having already rejected the unsupported shapes:
//!
//! * **E0721** — `await` inside a loop: the flat loop+dispatch
//!   machine cannot re-enter the middle of a structured loop without
//!   goto / full CFG conversion.
//! * **E0722** — `await` inside `defer` / `synchronized`, a `try`
//!   carrying a `finally`, or a `try`-with-resources: these fire
//!   cleanup at scope exit, and a suspension *is* an exit, so the
//!   protected scope would replay at every suspend. A bare
//!   `try`/`catch` (no `finally`) is **not** gated: the resume
//!   function re-establishes the catch dispatch block on every entry,
//!   so an `await` consumed inside the `try` routes its throw to the
//!   catch within the same invocation (see
//!   `transforms/async-exceptions.md`).
//! * **E0723** — `async fn main`: the process entry point cannot be
//!   a lazily-pumped coroutine.
//! * **E0724** — `spawn` of an async fn: the spawn thunk calls its
//!   target directly; composing thread + coroutine is queued.
//! * **E0725** — arena allocation in an async body: the arena resets
//!   at every function exit, and a suspension IS an exit — an
//!   arena-backed value would dangle across the await.
//! * **E0726** — an `async fn` with no suspension point (`await`,
//!   `.join()`, `.timeout(...)`): the machine would be a single state,
//!   i.e. a plain function paying frame + handle overhead for nothing —
//!   drop the `async`.

use crate::error::SemanticError;
use axle_common::abi::fn_name::MAIN;
use axle_hir::visitor::{walk_hir_block, walk_hir_expr, walk_hir_stmt, HirVisit};
use axle_hir::{HirCallTarget, HirExpr, HirExprKind, HirProgram, HirStmt, HirStmtKind};

/// Walk the program and push an error per violated async rule.
pub(crate) fn check(program: &HirProgram, errors: &mut Vec<SemanticError>) {
    for f in program.iter_user_functions() {
        // E0724 can appear in ANY body (a sync fn spawning an async
        // one); the body-shape rules only apply to async bodies.
        let mut v = AsyncRules {
            program,
            errors,
            in_async_body: f.is_async,
            loop_depth: 0,
            protected: None,
        };
        if f.is_async && f.name == MAIN {
            v.errors.push(SemanticError::async_main(f.span));
        }
        // E0723 (async main) is the primary diagnosis for `async fn main`;
        // don't also fire E0726 (no suspension) on the same function.
        if f.is_async && f.name != MAIN && !block_has_suspension(&f.body) {
            v.errors.push(SemanticError::async_without_await(f.span));
        }
        walk_hir_block(&mut v, &f.body);
    }
}

/// `true` when the body contains at least one suspension point —
/// an `await` (which `task.join()` also lowers to) or a `.timeout(ms)`.
fn block_has_suspension(body: &axle_hir::HirBlock) -> bool {
    struct Finder(bool);
    impl HirVisit for Finder {
        fn visit_expr(&mut self, e: &HirExpr) {
            if matches!(e.kind, HirExprKind::Await(_) | HirExprKind::AwaitTimeout(_)) {
                self.0 = true;
            }
            walk_hir_expr(self, e);
        }
    }
    let mut f = Finder(false);
    walk_hir_block(&mut f, body);
    f.0
}

struct AsyncRules<'a> {
    program: &'a HirProgram,
    errors: &'a mut Vec<SemanticError>,
    in_async_body: bool,
    loop_depth: u32,
    /// The innermost protected construct's display name, when inside
    /// one (`defer` / `try` / `synchronized`).
    protected: Option<&'static str>,
}

impl HirVisit for AsyncRules<'_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        match &stmt.kind {
            HirStmtKind::While(_)
            | HirStmtKind::DoWhile(_)
            | HirStmtKind::ForLoop(_)
            | HirStmtKind::ForOf(_) => {
                self.loop_depth += 1;
                walk_hir_stmt(self, stmt);
                self.loop_depth -= 1;
            }
            // A bare `try`/`catch` is suspension-safe: the resume
            // function re-establishes the catch dispatch block on every
            // entry, so an `await` consumed inside the try routes its
            // throw to the catch within the same invocation. A `finally`
            // (and a `try`-with-resources, whose implicit `close()` is a
            // finally) must replay on the suspend/resume edges — not yet
            // modelled — so those stay gated.
            HirStmtKind::TryCatch(tc) if tc.finally_block.is_none() => {
                walk_hir_stmt(self, stmt);
            }
            HirStmtKind::TryCatch(_) => self.scoped("try/finally", stmt),
            HirStmtKind::TryResources(_) => self.scoped("try-with-resources", stmt),
            HirStmtKind::Synchronized(_) => self.scoped("synchronized", stmt),
            HirStmtKind::Defer(_) => self.scoped("defer", stmt),
            _ => walk_hir_stmt(self, stmt),
        }
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        if self.in_async_body {
            match &expr.kind {
                // `.timeout(ms)` (`AwaitTimeout`) is a suspension just like
                // `await`: the flat loop+dispatch machine cannot re-enter a
                // structured loop, and a protected scope would replay its
                // cleanup at the suspend. Gate both the same way.
                HirExprKind::Await(_) | HirExprKind::AwaitTimeout(_) => {
                    if self.loop_depth > 0 {
                        self.errors
                            .push(SemanticError::async_await_in_loop(expr.span));
                    }
                    if let Some(ctx) = self.protected {
                        self.errors
                            .push(SemanticError::async_await_in_protected(ctx, expr.span));
                    }
                }
                HirExprKind::ArenaAlloc(_) => {
                    self.errors
                        .push(SemanticError::async_arena_alloc(expr.span));
                }
                _ => {}
            }
        }
        if let HirExprKind::Spawn(inner) = &expr.kind {
            if let HirExprKind::Call(call) = &inner.kind {
                if self.spawn_target_is_async(&call.target) {
                    self.errors.push(SemanticError::spawn_async_fn(expr.span));
                }
            }
        }
        walk_hir_expr(self, expr);
    }
}

impl AsyncRules<'_> {
    /// Whether a spawned call target resolves to an `async fn` — the
    /// `spawn async_fn()` composition E0724 rejects. Covers a free function
    /// and a method receiver (`spawn obj.asyncMethod()`) alike; an interface
    /// method cannot be `async` today, so it never matches.
    fn spawn_target_is_async(&self, target: &HirCallTarget) -> bool {
        match target {
            HirCallTarget::Function(fid) => self
                .program
                .functions
                .get(fid.0 as usize)
                .map(|f| f.is_async)
                .unwrap_or(false),
            HirCallTarget::Method { class, method } => self
                .program
                .resolve_method(*class, *method)
                .map(|f| f.is_async)
                .unwrap_or(false),
            _ => false,
        }
    }

    /// Walk `stmt` with `protected` set to `ctx`, restoring the
    /// previous (outer) protected context afterwards.
    fn scoped(&mut self, ctx: &'static str, stmt: &HirStmt) {
        let prev = self.protected;
        self.protected = Some(ctx);
        walk_hir_stmt(self, stmt);
        self.protected = prev;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::ErrorCode;
    use axle_diagnostics::Span;
    use axle_hir::{
        FunctionId, HirAwait, HirBlock, HirFunction, HirStmt, HirType, HirWhileStmt, LocalId,
        LoopUnrollDirective,
    };

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn await_expr() -> HirExpr {
        let fut = HirExpr::new(
            axle_hir::HirNodeId::new(0),
            sp(),
            HirType::Future(Box::new(HirType::I32)),
            HirExprKind::Local(LocalId::new(0)),
        );
        HirExpr::new(
            axle_hir::HirNodeId::new(0),
            sp(),
            HirType::I32,
            HirExprKind::Await(HirAwait {
                future: Box::new(fut),
                runtime: axle_hir::AwaitRuntime::Coro,
            }),
        )
    }

    fn async_fn_with(stmts: Vec<HirStmt>) -> HirProgram {
        let mut p = HirProgram::new();
        p.functions.push(HirFunction {
            id: FunctionId::new(0),
            name: "f".to_string(),
            is_async: true,
            body: HirBlock {
                stmts,
                result: None,
                span: sp(),
            },
            span: sp(),
            ..Default::default()
        });
        p
    }

    #[test]
    fn test_async_check_await_in_loop_emits_e0721() {
        let body = vec![HirStmt::new(
            HirStmtKind::While(HirWhileStmt {
                condition: HirExpr::new(
                    axle_hir::HirNodeId::new(0),
                    sp(),
                    HirType::Bool,
                    HirExprKind::BoolLiteral(true),
                ),
                body: HirBlock {
                    stmts: vec![HirStmt::new(HirStmtKind::Expression(await_expr()), sp())],
                    result: None,
                    span: sp(),
                },
                vectorize_hint: None,
                arena_per_iteration: false,
                unroll_directive: LoopUnrollDirective::default(),
            }),
            sp(),
        )];
        let p = async_fn_with(body);
        let mut errors = Vec::new();
        check(&p, &mut errors);
        assert!(errors.iter().any(|e| e.code == ErrorCode::E0721));
    }

    #[test]
    fn test_async_check_top_level_await_is_clean() {
        let body = vec![HirStmt::new(HirStmtKind::Expression(await_expr()), sp())];
        let p = async_fn_with(body);
        let mut errors = Vec::new();
        check(&p, &mut errors);
        assert!(errors.is_empty(), "unexpected: {:?}", errors);
    }

    /// A bare `try`/`catch` around an `await` is lifted: the resume
    /// function re-establishes the catch block on every entry, so the
    /// throw routes to the catch within one invocation.
    #[test]
    fn test_async_check_await_in_bare_try_is_clean() {
        use axle_hir::{HirCatchClause, HirTryCatchStmt, LocalId};
        let try_body = HirBlock {
            stmts: vec![HirStmt::new(HirStmtKind::Expression(await_expr()), sp())],
            result: None,
            span: sp(),
        };
        let catch = HirCatchClause {
            exception_types: vec![HirType::User(axle_hir::TypeId::new(1))],
            variable: LocalId::new(1),
            variable_name: "e".to_string(),
            body: HirBlock {
                stmts: vec![],
                result: None,
                span: sp(),
            },
            span: sp(),
        };
        let body = vec![HirStmt::new(
            HirStmtKind::TryCatch(HirTryCatchStmt {
                try_block: try_body,
                catches: vec![catch],
                finally_block: None,
            }),
            sp(),
        )];
        let p = async_fn_with(body);
        let mut errors = Vec::new();
        check(&p, &mut errors);
        assert!(
            !errors.iter().any(|e| e.code == ErrorCode::E0722),
            "bare try/catch must not gate await: {:?}",
            errors
        );
    }

    /// A `try` carrying a `finally` stays gated — the finally would
    /// have to replay on the suspend/resume edges.
    #[test]
    fn test_async_check_await_in_try_finally_emits_e0722() {
        use axle_hir::{HirTryCatchStmt, LocalId};
        let try_body = HirBlock {
            stmts: vec![HirStmt::new(HirStmtKind::Expression(await_expr()), sp())],
            result: None,
            span: sp(),
        };
        let _ = LocalId::new(0);
        let body = vec![HirStmt::new(
            HirStmtKind::TryCatch(HirTryCatchStmt {
                try_block: try_body,
                catches: vec![],
                finally_block: Some(HirBlock {
                    stmts: vec![],
                    result: None,
                    span: sp(),
                }),
            }),
            sp(),
        )];
        let p = async_fn_with(body);
        let mut errors = Vec::new();
        check(&p, &mut errors);
        assert!(
            errors.iter().any(|e| e.code == ErrorCode::E0722),
            "try/finally around await must gate: {:?}",
            errors
        );
    }

    #[test]
    fn test_async_check_async_main_emits_e0723() {
        let mut p = async_fn_with(vec![]);
        p.functions[0].name = "main".to_string();
        let mut errors = Vec::new();
        check(&p, &mut errors);
        assert!(errors.iter().any(|e| e.code == ErrorCode::E0723));
    }
}
