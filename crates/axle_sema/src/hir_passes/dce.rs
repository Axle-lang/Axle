//! HIR Dead Code Elimination.
//!
//! Two narrow shapes are removed today:
//!
//! 1. **Unused local with pure init.** A `let x : T = pure_expr;`
//!    whose `LocalId` never appears as `Local(_)` in any later
//!    expression of the function body is dropped. "Pure" is the
//!    same `is_pure_arith_leaf` predicate used by the inliner —
//!    literals, locals, params, `this`, and pure arith / bit /
//!    cmp trees over those leaves. Anything reachable through
//!    `Call` / `Field` / `Index` / `HeapAlloc` / … is conservatively
//!    kept (the init may have allocated, written, or thrown).
//!
//! 2. **Pure expression-statement.** `pure_expr;` (an expression
//!    used purely for its value, then discarded) is dropped when
//!    `is_pure_arith_leaf` accepts it. `f();` is kept because the
//!    call is the side-effect.
//!
//! Mutability is **ignored** in the read-set walk: a `mut` local
//! that is assigned but never read still counts as dead. Sema's
//! warnings on unused-mut still fire upstream.
//!
//! Transitive elimination (a `let x = …;` whose only read is
//! itself eliminated by step 1 / 2) is achieved by re-running the
//! pass to fixed point — capped at three iterations to avoid
//! pathological inputs (no real program needs more).

use axle_hir::visitor::{
    walk_hir_block, walk_hir_block_mut, walk_hir_expr, walk_hir_stmt, HirVisit, HirVisitMut,
};
use axle_hir::{HirBlock, HirExpr, HirExprKind, HirProgram, HirStmt, HirStmtKind};
use std::collections::HashSet;

const MAX_FIXEDPOINT_ITERATIONS: u32 = 3;

pub(super) fn run(program: &mut HirProgram) {
    let mut pruner = DcePruner;
    for f in &mut program.functions {
        if f.is_native {
            continue;
        }
        pruner.visit_block(&mut f.body);
    }
    for l in &mut program.lambdas {
        pruner.visit_block(&mut l.body);
    }
}

struct DcePruner;

impl HirVisitMut for DcePruner {
    fn visit_block(&mut self, block: &mut HirBlock) {
        // Recurse into nested blocks first — each runs its own fixed
        // point via this same `visit_block`. Pruning a nested block
        // can drop the last read of an outer local, so this must
        // happen before the top-level liveness scan below sees it. A
        // nested block's liveness is computed over itself alone, so one
        // pass suffices. The canonical descent also reaches
        // block-expressions (`let x = { … }`).
        walk_hir_block_mut(self, block);
        // Fixed point over this block's own statements: a `retain` that
        // drops a binding can free a later one (transitive death), so
        // re-scan until the statement count stabilises (capped, like
        // every other phase, to bound pathological inputs).
        for _ in 0..MAX_FIXEDPOINT_ITERATIONS {
            let live = collect_live_locals(block);
            let before_len = block.stmts.len();
            block.stmts.retain(|s| !is_dead(s, &live));
            if block.stmts.len() == before_len {
                break;
            }
        }
    }
}

fn is_dead(stmt: &HirStmt, live: &HashSet<u32>) -> bool {
    match &stmt.kind {
        HirStmtKind::VariableDecl(d) => {
            let init_pure = d
                .init
                .as_ref()
                .map(HirExpr::is_pure_arith_leaf)
                .unwrap_or(true);
            init_pure && !live.contains(&d.local.0)
        }
        HirStmtKind::Expression(e) => e.is_pure_arith_leaf(),
        _ => false,
    }
}

fn collect_live_locals(block: &HirBlock) -> HashSet<u32> {
    let mut v = LocalReadCollector(HashSet::new());
    v.visit_block(block);
    v.0
}

struct LocalReadCollector(HashSet<u32>);

impl HirVisit for LocalReadCollector {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Local(id) = &expr.kind {
            self.0.insert(id.0);
        }
        walk_hir_expr(self, expr);
    }
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        // Reads inside a VariableDecl's init should count as reads
        // of those locals.
        walk_hir_stmt(self, stmt);
    }
    fn visit_block(&mut self, block: &HirBlock) {
        walk_hir_block(self, block);
    }
}
