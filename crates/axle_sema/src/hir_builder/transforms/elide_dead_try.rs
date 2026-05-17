//! Drop a `try { body } catch (…) {…}` wrapper when `body` provably
//! cannot throw.
//!
//! The catch arms of such a wrapper are dead by construction: no
//! exception can reach them. Stripping the wrapper removes the
//! catch-dispatch machinery (cleanup stack pushes, dispatch BBs,
//! `axle_take_exception` calls) that codegen would otherwise emit
//! for nothing.
//!
//! Runs after [`super::super::analysis::may_throw::compute`] so the
//! callee-throwability oracle is populated. The pass itself is
//! conservative: only call sites whose target resolves precisely to
//! a `HirCallTarget::Function(id)` are checked against the
//! `may_throw` set; method / constructor / builtin / lambda /
//! import calls stay treated as "may throw" so the rewrite is
//! never unsound — it just fires less aggressively than it could.
//!
//! Behaviour change: catch arms with side-effects (e.g.
//! `catch (X) { log_unreachable(); }`) lose their side-effect when
//! the wrapper is stripped. That is intentional — the rule is
//! "dead code goes away"; if a catch arm has a side-effect the
//! programmer relied on running, the body wasn't dead.

use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt, walk_hir_stmt_mut, HirVisit, HirVisitMut};
use axle_hir::{
    FunctionId, HirBlock, HirCallTarget, HirExpr, HirExprKind, HirProgram, HirStmt, HirStmtKind,
};
use std::collections::HashSet;

/// Walk every function and lambda body, replacing each `TryCatch`
/// whose try-block cannot throw with a plain `Block(try_block)`.
pub fn run(program: &mut HirProgram) {
    let may_throw = program.may_throw.clone();
    for f in &mut program.functions {
        if f.is_native {
            continue;
        }
        let mut elider = TryElider {
            may_throw: &may_throw,
        };
        elider.visit_block(&mut f.body);
    }
    for l in &mut program.lambdas {
        let mut elider = TryElider {
            may_throw: &may_throw,
        };
        elider.visit_block(&mut l.body);
    }
}

struct TryElider<'a> {
    may_throw: &'a HashSet<FunctionId>,
}

impl<'a> HirVisitMut for TryElider<'a> {
    fn visit_stmt(&mut self, stmt: &mut HirStmt) {
        // Recurse first so nested TryCatch shapes are simplified
        // bottom-up: an inner `try` whose body simplifies to a plain
        // block may flip the outer try-body to non-throwing.
        walk_hir_stmt_mut(self, stmt);
        if let HirStmtKind::TryCatch(tc) = &mut stmt.kind {
            if !block_can_throw(&tc.try_block, self.may_throw) {
                let placeholder_span = tc.try_block.span;
                let body =
                    std::mem::replace(&mut tc.try_block, HirBlock::new(vec![], placeholder_span));
                stmt.kind = HirStmtKind::Block(body);
            }
        }
    }
}

/// `true` iff `block` contains a `HirStmtKind::Throw` or a `Call` to
/// a callee that may itself throw. Conservative for unresolved call
/// targets (Method / Constructor / Builtin / Lambda / Import) —
/// those count as potentially-throwing so the elision stays sound
/// without re-implementing `may_throw::compute`'s lookup tables.
fn block_can_throw(block: &HirBlock, may_throw: &HashSet<FunctionId>) -> bool {
    let mut scanner = ThrowScanner {
        may_throw,
        found: false,
    };
    HirVisit::visit_block(&mut scanner, block);
    scanner.found
}

struct ThrowScanner<'a> {
    may_throw: &'a HashSet<FunctionId>,
    found: bool,
}

impl<'a> HirVisit for ThrowScanner<'a> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if self.found {
            return;
        }
        if matches!(stmt.kind, HirStmtKind::Throw(_)) {
            self.found = true;
            return;
        }
        walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        if self.found {
            return;
        }
        if let HirExprKind::Call(call) = &expr.kind {
            match &call.target {
                HirCallTarget::Function(id) => {
                    if self.may_throw.contains(id) {
                        self.found = true;
                        return;
                    }
                }
                // Conservatively treat as may-throw: precise resolution
                // would require the same ctor/method tables
                // `may_throw::compute` builds. Until that lookup is
                // shared, refusing to elide here keeps the rewrite
                // sound.
                HirCallTarget::Method { .. }
                | HirCallTarget::Constructor(_)
                | HirCallTarget::Builtin(_)
                | HirCallTarget::Lambda(_)
                | HirCallTarget::Import(_) => {
                    self.found = true;
                    return;
                }
            }
        }
        walk_hir_expr(self, expr);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_diagnostics::Span;
    use axle_hir::{
        FunctionId, HirBlock, HirCatchClause, HirExpr, HirExprKind, HirFunction, HirFunctionKind,
        HirNodeId, HirParameter, HirProgram, HirStmt, HirStmtKind, HirTryCatchStmt, HirType,
        InlineHint, LocalId,
    };

    fn sp() -> Span {
        Span::dummy()
    }

    fn lit(v: i64) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::I32,
            HirExprKind::IntLiteral(v),
        )
    }

    fn pure_body(value: i64) -> HirBlock {
        HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Expression(lit(value)), sp())],
            sp(),
        )
    }

    fn dummy_fn(name: &str, body: HirBlock) -> HirFunction {
        HirFunction {
            kind: HirFunctionKind::Free,
            id: FunctionId::new(0),
            name: name.into(),
            params: Vec::<HirParameter>::new(),
            return_type: HirType::Unit,
            body,
            throws: vec![],
            is_async: false,
            is_native: false,
            locals: vec![],
            span: sp(),
            fp_mode: axle_hir::FpMode::default(),
            may_throw: false,
            uses_arena: false,
            ctor_inits_all: false,
            effective_return_type: HirType::Unit,
            inline_hint: InlineHint::default(),
        }
    }

    /// A try whose body has no throw + no call collapses to a plain
    /// Block. Dummy catch arm with a side-effect-free body just to
    /// confirm it's discarded along with the wrapper.
    #[test]
    fn elides_try_with_pure_body() {
        let catch = HirCatchClause {
            exception_type: HirType::HeapOwned(Box::new(HirType::I32)),
            variable: LocalId(0),
            variable_name: "e".into(),
            body: HirBlock::new(vec![], sp()),
            span: sp(),
        };
        let try_stmt = HirStmt::new(
            HirStmtKind::TryCatch(HirTryCatchStmt {
                try_block: pure_body(42),
                catches: vec![catch],
            }),
            sp(),
        );
        let body = HirBlock::new(vec![try_stmt], sp());
        let mut program = HirProgram::new();
        program.push_function(dummy_fn("f", body));
        // `may_throw` stays empty — no callee can throw, the body has
        // no direct throw.
        run(&mut program);
        let f = &program.functions[0];
        assert_eq!(f.body.stmts.len(), 1);
        match &f.body.stmts[0].kind {
            HirStmtKind::Block(b) => {
                assert_eq!(b.stmts.len(), 1);
            }
            other => panic!("expected Block, got {:?}", other),
        }
    }

    /// A try whose body contains an explicit `throw` stays wrapped.
    #[test]
    fn preserves_try_with_direct_throw() {
        let catch = HirCatchClause {
            exception_type: HirType::HeapOwned(Box::new(HirType::I32)),
            variable: LocalId(0),
            variable_name: "e".into(),
            body: HirBlock::new(vec![], sp()),
            span: sp(),
        };
        let try_block = HirBlock::new(vec![HirStmt::new(HirStmtKind::Throw(lit(1)), sp())], sp());
        let try_stmt = HirStmt::new(
            HirStmtKind::TryCatch(HirTryCatchStmt {
                try_block,
                catches: vec![catch],
            }),
            sp(),
        );
        let body = HirBlock::new(vec![try_stmt], sp());
        let mut program = HirProgram::new();
        program.push_function(dummy_fn("f", body));
        run(&mut program);
        let f = &program.functions[0];
        assert!(matches!(f.body.stmts[0].kind, HirStmtKind::TryCatch(_)));
    }

    /// A call to a function in `may_throw` keeps the wrapper alive.
    #[test]
    fn preserves_try_with_call_to_throwing_callee() {
        use axle_hir::{HirCallExpr, HirCallTarget};
        let throwing_id = FunctionId::new(7);
        let call = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::Unit,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Function(throwing_id),
                args: vec![],
            }),
        );
        let try_block = HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Expression(call), sp())],
            sp(),
        );
        let catch = HirCatchClause {
            exception_type: HirType::HeapOwned(Box::new(HirType::I32)),
            variable: LocalId(0),
            variable_name: "e".into(),
            body: HirBlock::new(vec![], sp()),
            span: sp(),
        };
        let try_stmt = HirStmt::new(
            HirStmtKind::TryCatch(HirTryCatchStmt {
                try_block,
                catches: vec![catch],
            }),
            sp(),
        );
        let body = HirBlock::new(vec![try_stmt], sp());
        let mut program = HirProgram::new();
        program.push_function(dummy_fn("f", body));
        program.may_throw.insert(throwing_id);
        run(&mut program);
        let f = &program.functions[0];
        assert!(matches!(f.body.stmts[0].kind, HirStmtKind::TryCatch(_)));
    }
}
