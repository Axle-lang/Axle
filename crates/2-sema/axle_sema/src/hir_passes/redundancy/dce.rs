//! HIR Dead Code Elimination.
//!
//! Two narrow shapes are removed:
//!
//! 1. **Unused local with pure init.** A `let x : T = pure_expr;`
//!    whose `LocalId` never appears as `Local(_)` in any later
//!    expression of the function body is dropped. "Pure" is the
//!    same `is_pure_arith_leaf` predicate used by the inliner —
//!    literals, locals, params, `self`, and pure arith / bit /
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
//! pass to fixed point — see [`prune_to_fixpoint`] for the round
//! budget and which way exhausting it runs.

use std::collections::HashSet;

use axle_common::limits;
use axle_hir::visitor::{
    walk_hir_block_mut, walk_hir_expr, walk_hir_lvalue, walk_hir_stmt, HirVisit, HirVisitMut,
};
use axle_hir::{
    CaptureSource, HirBlock, HirExpr, HirExprKind, HirLValue, HirProgram, HirStmt, HirStmtKind,
    LocalId,
};

use axle_sema_kernel::dataflow::iterate_to_fixpoint;

pub(in crate::hir_passes) fn run(program: &mut HirProgram) {
    let mut pruner = DcePruner;
    for f in program.iter_user_functions_mut() {
        pruner.visit_block(&mut f.body);
    }
    for l in &mut program.lambdas {
        pruner.visit_block(&mut l.body);
    }
}

struct DcePruner;

impl HirVisitMut for DcePruner {
    fn visit_block(&mut self, block: &mut HirBlock) {
        // Recurse first: pruning a nested block can drop the last read of an
        // outer local, so the top-level liveness scan below must run on the
        // already-pruned inner blocks. The canonical descent also reaches
        // block-expressions (`let x = { … }`).
        walk_hir_block_mut(self, block);
        prune_to_fixpoint(block, limits::HIR_REWRITE_FIXPOINT_ROUNDS);
    }
}

/// Drop this block's dead statements until a round removes none, or
/// `max_rounds` elapse. The round is re-run because a `retain` that drops a
/// binding can kill a later one (transitive death), and the statement count is
/// the state the kernel engine tests for stability.
///
/// Returns whether the fixpoint was reached. **A capped run is kept, not
/// discarded**: each removal is justified by the liveness of the statements as
/// they stood, so the truncation only leaves dead code standing — it costs an
/// optimisation and cannot remove a live binding. That is the opposite
/// direction from a proof fixpoint, whose capped state must be thrown away
/// (see [`limits::HIR_REWRITE_FIXPOINT_ROUNDS`]).
fn prune_to_fixpoint(block: &mut HirBlock, max_rounds: u32) -> bool {
    let stmt_count = block.stmts.len();
    iterate_to_fixpoint(stmt_count, max_rounds, |_| {
        let live = LiveLocals::of(block);
        block.stmts.retain(|s| !live.leaves_dead(s));
        block.stmts.len()
    })
    .converged
}

/// The locals a block reads, writes or captures — the ones a `VariableDecl`
/// must not be dropped for.
struct LiveLocals {
    locals: HashSet<LocalId>,
}

impl LiveLocals {
    fn of(block: &HirBlock) -> Self {
        let mut live = Self {
            locals: HashSet::new(),
        };
        live.visit_block(block);
        live
    }

    /// Whether `stmt` binds an unused local to a pure value, or computes a pure
    /// value only to discard it.
    fn leaves_dead(&self, stmt: &HirStmt) -> bool {
        if let HirStmtKind::VariableDecl(d) = &stmt.kind {
            let init_pure = d.init.as_ref().is_none_or(HirExpr::is_pure_arith_leaf);
            return init_pure && !self.locals.contains(&d.local);
        }
        if let HirStmtKind::Expression(e) = &stmt.kind {
            return e.is_pure_arith_leaf();
        }
        false
    }
}

impl HirVisit for LiveLocals {
    /// A teardown statement names its binding by `LocalId`, not through an
    /// expression, so the canonical descent never reports it as a read. Dropping
    /// the `VariableDecl` under it leaves the release reading an unbound local.
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::DropEnumPayload { local, .. }
        | HirStmtKind::DropClosureEnv {
            env_local: local, ..
        } = &stmt.kind
        {
            self.locals.insert(*local);
        }
        walk_hir_stmt(self, stmt);
    }
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Local(id) = &expr.kind {
            self.locals.insert(*id);
        }
        walk_hir_expr(self, expr);
    }
    fn visit_lvalue(&mut self, lvalue: &HirLValue) {
        // A write target keeps its root local alive: dropping the
        // `VariableDecl` while an assignment to the same local survives leaves
        // codegen with an unbound local. A bare `Local` target is the root;
        // `Field` / `Index` / `Deref` reach it through a receiver the canonical
        // descent visits as a `Local(_)` read.
        if let HirLValue::Local(id) = lvalue {
            self.locals.insert(*id);
        }
        walk_hir_lvalue(self, lvalue);
    }
    fn visit_capture_source(&mut self, source: &axle_hir::CaptureSource) {
        // A closure reads its captured source in the creating frame, so that
        // local must stay bound.
        if let CaptureSource::Local(id) = source {
            self.locals.insert(*id);
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_common::Mutability;
    use axle_diagnostics::Span;
    use axle_hir::{
        HirAssignExpr, HirFunction, HirNodeId, HirType, HirVariableDecl, LocalId, TypeId,
    };

    use super::*;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn int(v: i128) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::I32,
            HirExprKind::IntLiteral(v),
        )
    }

    fn decl_stmt(id: u32, init: HirExpr) -> HirStmt {
        HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(id),
                name: "x".into(),
                ty: HirType::I32,
                init: Some(init),
                mutability: Mutability::Mutable,
            }),
            sp(),
        )
    }

    fn assign_stmt(id: u32, value: HirExpr) -> HirStmt {
        let assign = HirExpr::new(
            HirNodeId::new(1),
            sp(),
            HirType::Unit,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Local(LocalId::new(id)),
                value: Box::new(value),
            }),
        );
        HirStmt::new(HirStmtKind::Expression(assign), sp())
    }

    #[test]
    fn test_dce_keeps_decl_when_local_only_written() {
        // `let x = 5; x = 7;` — `x` is never read, only written. The
        // assignment survives (it is not a pure leaf), so the decl that
        // binds the slot it writes must survive too; otherwise codegen
        // faces an unbound local.
        let body = HirBlock::new(vec![decl_stmt(1, int(5)), assign_stmt(1, int(7))], sp());
        let mut prog = HirProgram::new();
        prog.push_function(HirFunction {
            name: "f".into(),
            body,
            span: sp(),
            ..Default::default()
        });
        run(&mut prog);
        assert_eq!(
            prog.functions[0].body.stmts.len(),
            2,
            "decl backing a written local must not be eliminated"
        );
    }

    #[test]
    fn test_dce_drops_decl_when_local_never_used() {
        // `let x = 5;` with no read and no write — pure init, dead.
        let body = HirBlock::new(vec![decl_stmt(1, int(5))], sp());
        let mut prog = HirProgram::new();
        prog.push_function(HirFunction {
            name: "f".into(),
            body,
            span: sp(),
            ..Default::default()
        });
        run(&mut prog);
        assert_eq!(
            prog.functions[0].body.stmts.len(),
            0,
            "pure unused decl should be eliminated"
        );
    }

    #[test]
    fn test_dce_keeps_decl_read_only_by_an_enum_payload_drop() {
        // `let b = a; drop_enum(b);` — the teardown names `b` by id, so the
        // decl must outlive it even though `a` is a pure init.
        let drop = HirStmt::new(
            HirStmtKind::DropEnumPayload {
                local: LocalId::new(2),
                enum_ty: TypeId::new(1),
            },
            sp(),
        );
        let body = HirBlock::new(
            vec![decl_stmt(1, int(5)), decl_stmt(2, local_read(1)), drop],
            sp(),
        );
        let mut prog = HirProgram::new();
        prog.push_function(HirFunction {
            name: "f".into(),
            body,
            span: sp(),
            ..Default::default()
        });
        run(&mut prog);
        assert_eq!(prog.functions[0].body.stmts.len(), 3);
    }

    fn local_read(id: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(2),
            sp(),
            HirType::I32,
            HirExprKind::Local(LocalId::new(id)),
        )
    }

    /// `let a = 5; let b = a;` — `b` dies on the first round, which is what
    /// makes `a` dead on the second. Two removals plus the confirmation round
    /// is exactly the transitive shape the budget is sized for.
    fn transitive_chain() -> HirBlock {
        HirBlock::new(
            vec![decl_stmt(1, int(5)), decl_stmt(2, local_read(1))],
            sp(),
        )
    }

    #[test]
    fn test_prune_to_fixpoint_converges_and_removes_the_transitive_chain() {
        let mut block = transitive_chain();
        assert!(
            prune_to_fixpoint(&mut block, limits::HIR_REWRITE_FIXPOINT_ROUNDS),
            "a two-link chain settles within the budget"
        );
        assert!(block.stmts.is_empty());
    }

    #[test]
    fn test_prune_to_fixpoint_capped_leaves_the_surviving_binding_standing() {
        // One round only: `b` goes, `a` does not. The capped run reports it,
        // and what it left behind is *more* code, never a removed live one.
        let mut block = transitive_chain();
        assert!(
            !prune_to_fixpoint(&mut block, 1),
            "one round cannot reach the fixpoint of a two-link chain"
        );
        assert_eq!(
            block.stmts.len(),
            1,
            "exhausting the budget leaves dead code standing, it does not remove live code"
        );
    }
}
