//! Concurrency restriction on capturing closures (**E0734**).
//!
//! A capturing closure ([`HirExprKind::Closure`]) owns an environment
//! allocated in — and released by — its creating frame. Letting one cross
//! a `spawn` (a new thread reads the environment past the frame) or live
//! inside an `async` body (the coroutine frame suspends and resumes across
//! the environment's scope-exit teardown) could leave the environment
//! dangling. Both are rejected conservatively rather than risk a
//! use-after-free: any function value that may carry an environment — a
//! literal `Closure`, a binding that holds one, or a call returning one
//! (every `Function`-typed value except a bare `FnValue`, whose environment
//! is null) — is refused inside a `spawn` subtree or an `async` body.
//!
//! Read-only: it walks the lowered HIR and only appends diagnostics. The
//! per-lambda capture-set restrictions (by-value scalars or a co-owned
//! `Shared<T>`, no `self`, no nested capture, no writes — E0700 / E0731 /
//! E0733) are enforced earlier, at lambda lowering; this pass owns only the
//! concurrency gate.

use axle_hir::visitor::{walk_hir_expr, HirVisit};
use axle_hir::{HirExpr, HirExprKind, HirFunction, HirProgram, HirType};

use crate::error::SemanticError;
use crate::hir_checks::harness;

/// Run the capturing-closure concurrency check on every user function.
pub(crate) fn check(program: &HirProgram, errors: &mut Vec<SemanticError>) {
    harness::for_each_user_function(program, errors, check_function);
}

fn check_function(f: &HirFunction, errors: &mut Vec<SemanticError>) {
    let mut walk = ClosureConcurrencyWalk {
        in_async_fn: f.is_async,
        spawn_depth: 0,
        errors,
    };
    walk.visit_block(&f.body);
}

struct ClosureConcurrencyWalk<'a> {
    /// Whether the enclosing function is `async` — any closure in it is
    /// conservatively rejected (it could be live across a suspension).
    in_async_fn: bool,
    /// Nesting depth of `spawn` subtrees currently being walked.
    spawn_depth: u32,
    errors: &'a mut Vec<SemanticError>,
}

impl ClosureConcurrencyWalk<'_> {
    /// A function value that may carry a captured environment: any
    /// `Function`-typed expression other than a bare [`HirExprKind::FnValue`]
    /// (whose environment is statically null). A capturing closure's
    /// environment is owned by its creating frame, so a `Local` holding one,
    /// a call that returns one, or a literal `Closure` all carry it across a
    /// thread / suspension. A bare function reference is safe.
    fn carries_environment(&self, expr: &HirExpr) -> bool {
        matches!(expr.ty, HirType::Function(_)) && !matches!(expr.kind, HirExprKind::FnValue(_))
    }
}

impl HirVisit for ClosureConcurrencyWalk<'_> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Spawn(inner) = &expr.kind {
            // Everything reachable from the spawned expression crosses the
            // thread boundary. Walking `inner` here covers the whole subtree,
            // so return instead of falling through to a second walk.
            self.spawn_depth += 1;
            self.visit_expr(inner);
            self.spawn_depth -= 1;
            return;
        }
        if (self.in_async_fn || self.spawn_depth > 0) && self.carries_environment(expr) {
            self.errors
                .push(SemanticError::closure_in_concurrency(expr.span));
        }
        walk_hir_expr(self, expr);
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir::{
        Capture, CaptureMode, CaptureSource, EnvTier, FnAbi, FunctionId, HirBlock, HirClosure,
        HirExpr, HirExprKind, HirFunction, HirNodeId, HirStmt, HirStmtKind, HirType, LocalId,
    };

    use super::*;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn closure_expr() -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::Function(axle_hir::FunctionSig {
                params: vec![],
                return_type: Box::new(HirType::I32),
                is_async: false,
                is_variadic: false,
                abi: FnAbi::Axle,
            }),
            HirExprKind::Closure(HirClosure {
                escape: Default::default(),
                fid: FunctionId::new(0),
                captures: vec![Capture {
                    source: CaptureSource::Local(LocalId::new(0)),
                    ty: HirType::I32,
                    mode: CaptureMode::ByValueCopy,
                    refcount_on_capture: false,
                    nullability: Default::default(),
                }],
                env_tier: EnvTier::Heap,
            }),
        )
    }

    #[test]
    fn test_closure_in_spawn_is_rejected() {
        // `spawn <closure>` — a capturing closure crossing the thread
        // boundary is rejected (E0734).
        let spawn = HirExpr::new(
            HirNodeId::new(1),
            sp(),
            HirType::I64,
            HirExprKind::Spawn(Box::new(closure_expr())),
        );
        let f = HirFunction {
            name: "f".into(),
            body: HirBlock::new(
                vec![HirStmt::new(HirStmtKind::Expression(spawn), sp())],
                sp(),
            ),
            span: sp(),
            ..Default::default()
        };
        let mut errors = Vec::new();
        check_function(&f, &mut errors);
        assert_eq!(errors.len(), 1, "a spawned closure must be rejected");
    }

    #[test]
    fn test_closure_in_sync_fn_is_allowed() {
        // A capturing closure used entirely within a synchronous, non-spawn
        // context is fine.
        let f = HirFunction {
            name: "f".into(),
            body: HirBlock::new(
                vec![HirStmt::new(HirStmtKind::Expression(closure_expr()), sp())],
                sp(),
            ),
            span: sp(),
            ..Default::default()
        };
        let mut errors = Vec::new();
        check_function(&f, &mut errors);
        assert!(errors.is_empty(), "a synchronous closure is allowed");
    }

    #[test]
    fn test_closure_in_async_fn_is_rejected() {
        // A capturing closure inside an `async` body could outlive a
        // suspension — rejected (E0734).
        let f = HirFunction {
            name: "f".into(),
            is_async: true,
            body: HirBlock::new(
                vec![HirStmt::new(HirStmtKind::Expression(closure_expr()), sp())],
                sp(),
            ),
            span: sp(),
            ..Default::default()
        };
        let mut errors = Vec::new();
        check_function(&f, &mut errors);
        assert_eq!(errors.len(), 1, "a closure in an async fn must be rejected");
    }
}
