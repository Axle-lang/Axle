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

use axle_hir::visitor::{walk_hir_block, walk_hir_expr, walk_hir_stmt, HirVisit};
use axle_hir::{HirBlock, HirExpr, HirExprKind, HirFunction, HirProgram, HirStmt, HirStmtKind};
use std::collections::HashSet;

const MAX_FIXEDPOINT_ITERATIONS: u32 = 3;

pub(super) fn run(program: &mut HirProgram) {
    for f in &mut program.functions {
        run_on_function(f);
    }
    for l in &mut program.lambdas {
        run_on_block(&mut l.body);
    }
}

fn run_on_function(f: &mut HirFunction) {
    if f.is_native {
        return;
    }
    run_on_block(&mut f.body);
}

fn run_on_block(block: &mut HirBlock) {
    for _ in 0..MAX_FIXEDPOINT_ITERATIONS {
        let live = collect_live_locals(block);
        let before_len = block.stmts.len();
        prune_block(block, &live);
        if block.stmts.len() == before_len {
            break;
        }
    }
}

fn prune_block(block: &mut HirBlock, live: &HashSet<u32>) {
    block.stmts.retain(|s| !is_dead(s, live));
    // Recurse into compound statements so nested blocks get the
    // same treatment.
    for s in &mut block.stmts {
        recurse_into_stmt(s);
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

fn recurse_into_stmt(stmt: &mut HirStmt) {
    match &mut stmt.kind {
        HirStmtKind::If(s) => {
            run_on_block(&mut s.then_block);
            if let Some(b) = s.else_block.as_mut() {
                run_on_block(b);
            }
            if let Some(ei) = s.else_if.as_mut() {
                recurse_into_stmt(ei);
            }
        }
        HirStmtKind::While(s) => run_on_block(&mut s.body),
        HirStmtKind::DoWhile(s) => run_on_block(&mut s.body),
        HirStmtKind::ForLoop(s) => run_on_block(&mut s.body),
        HirStmtKind::ForOf(s) => run_on_block(&mut s.body),
        HirStmtKind::ForIn(s) => run_on_block(&mut s.body),
        HirStmtKind::Block(b) => run_on_block(b),
        HirStmtKind::Switch(s) => {
            for case in &mut s.cases {
                run_on_block(&mut case.body);
            }
            if let Some(d) = s.default.as_mut() {
                run_on_block(d);
            }
        }
        HirStmtKind::TryCatch(s) => {
            run_on_block(&mut s.try_block);
            for c in &mut s.catches {
                run_on_block(&mut c.body);
            }
        }
        HirStmtKind::TryResources(s) => run_on_block(&mut s.body),
        HirStmtKind::Synchronized(s) => run_on_block(&mut s.body),
        HirStmtKind::Defer(inner) => recurse_into_stmt(inner),
        // Leaf statements with no nested block to prune. Enumerated
        // explicitly (no wildcard) so a new block-bearing
        // `HirStmtKind` breaks compilation here instead of escaping
        // dead-code elimination.
        HirStmtKind::VariableDecl(_)
        | HirStmtKind::Expression(_)
        | HirStmtKind::Return(_)
        | HirStmtKind::Break
        | HirStmtKind::Continue
        | HirStmtKind::Throw(_)
        | HirStmtKind::Free(_)
        | HirStmtKind::FreeArray { .. }
        | HirStmtKind::StringFree(_)
        | HirStmtKind::MutexDestroy(_)
        | HirStmtKind::StackDtor { .. }
        | HirStmtKind::SuperCall(_)
        | HirStmtKind::Unset(_)
        | HirStmtKind::ArrayFill(_)
        | HirStmtKind::ArrayCopy(_)
        | HirStmtKind::NestedItem(_)
        | HirStmtKind::Error => {}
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
