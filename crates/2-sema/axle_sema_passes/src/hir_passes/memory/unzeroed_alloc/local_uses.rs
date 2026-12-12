//! `LocalId` reference scanner shared by the unzeroed-alloc detection
//! gates. Rides `HirVisit` so every HIR variant is covered without
//! re-implementing walker logic here.

use axle_hir_core::ids::LocalId;

use axle_hir::expr::{HirExpr, HirExprKind, HirLValue, RootBinding, WriteReach};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};
use axle_hir::visitor;
use axle_hir::visitor::HirVisit;

/// Visitor that flips `found = true` the first time it sees a
/// reference to `target`.
struct LocalUseFinder {
    target: LocalId,
    found: bool,
}

impl HirVisit for LocalUseFinder {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if self.found {
            return;
        }
        if let HirExprKind::Local(id) = &expr.kind {
            if *id == self.target {
                self.found = true;
                return;
            }
        }
        visitor::walk_hir_expr(self, expr);
    }

    fn visit_lvalue(&mut self, lvalue: &HirLValue) {
        if self.found {
            return;
        }
        if let Some(id) = lvalue.as_local() {
            if id == self.target {
                self.found = true;
                return;
            }
        }
        visitor::walk_hir_lvalue(self, lvalue);
    }
}

pub(super) fn expr_references_local(expr: &HirExpr, local: LocalId) -> bool {
    let mut f = LocalUseFinder {
        target: local,
        found: false,
    };
    f.visit_expr(expr);
    f.found
}

pub(super) fn stmt_references_local(stmt: &HirStmt, local: LocalId) -> bool {
    let mut f = LocalUseFinder {
        target: local,
        found: false,
    };
    f.visit_stmt(stmt);
    f.found
}

/// Visitor that flips `found = true` on the first iteration-diverting
/// statement: `break` / `continue` / `return` / `throw`. Rides
/// `HirVisit`, so it descends into nested loops too — a `break` /
/// `continue` there actually targets the inner loop and is harmless,
/// but flagging it merely keeps the (always-sound) zero-fill, never
/// drops it wrongly. Conservative by construction.
struct DivertFinder {
    found: bool,
}

impl HirVisit for DivertFinder {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if self.found {
            return;
        }
        if matches!(
            stmt.kind,
            HirStmtKind::Break
                | HirStmtKind::Continue
                | HirStmtKind::Return(_)
                | HirStmtKind::Throw(_)
        ) {
            self.found = true;
            return;
        }
        visitor::walk_hir_stmt(self, stmt);
    }
}

/// `true` when `block`'s statements can divert control away from a
/// per-iteration store: any `break` / `continue` / `return` / `throw`
/// reachable in the body. The exhaustive-fill proof requires the
/// canonical store to run on every iteration, so any diversion forces
/// the zero-fill to be retained.
pub(super) fn block_can_divert(block: &HirBlock) -> bool {
    let mut f = DivertFinder { found: false };
    f.visit_block(block);
    f.found
}

/// `true` when `stmt` can leave the enclosing block. Used while scanning
/// forward from a buffer's declaration to its fill loop: a statement that
/// may `return` / `throw` before the fill runs would leave the buffer's
/// elements raw.
pub(super) fn stmt_can_divert(stmt: &HirStmt) -> bool {
    let mut f = DivertFinder { found: false };
    f.visit_stmt(stmt);
    f.found
}

/// Visitor that flips `found = true` when `target` is the subject of a
/// *write*: an assignment / compound-assignment / inc-dec target, or
/// the operand of an `&target` address-of. A plain read (the canonical
/// `arr[idx]` read of the induction variable) does not trip it.
struct BindingMutationFinder {
    target: RootBinding,
    found: bool,
}

impl HirVisit for BindingMutationFinder {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if self.found {
            return;
        }
        let written = expr
            .kind
            .write()
            .and_then(|write| write.binding(WriteReach::Rooted));
        if written == Some(self.target) {
            self.found = true;
            return;
        }
        visitor::walk_hir_expr(self, expr);
    }
}

/// `true` when any statement in `stmts` mutates `local` (assigns to it,
/// compound-assigns, increments/decrements, or takes its address). Used
/// to reject a fill loop whose induction variable is rewritten inside
/// the body: with the index mutated, the `0..N` range cannot prove each
/// index is visited exactly once, so the zero-fill must be retained.
pub(super) fn stmts_mutate_binding(stmts: &[HirStmt], binding: RootBinding) -> bool {
    let mut f = BindingMutationFinder {
        target: binding,
        found: false,
    };
    for s in stmts {
        f.visit_stmt(s);
        if f.found {
            return true;
        }
    }
    f.found
}

/// `true` when `block` mutates `binding` in a statement or in its tail value,
/// which lives outside `block.stmts`.
pub(super) fn block_mutates_binding(block: &HirBlock, binding: RootBinding) -> bool {
    let in_tail = match &block.result {
        Some(tail) => expr_mutates_binding(tail, binding),
        None => false,
    };
    stmts_mutate_binding(&block.stmts, binding) || in_tail
}

/// `true` when every iteration runs the whole of `body` once with `induction`
/// holding the value its range gave it: nothing leaves early and nothing writes
/// the induction, in a statement or in the tail value.
///
/// A skipped store or a rewritten index stops the range from proving that each
/// index is visited exactly once.
pub(super) fn block_runs_every_iteration_unchanged(body: &HirBlock, induction: LocalId) -> bool {
    !block_can_divert(body) && !block_mutates_binding(body, RootBinding::Local(induction))
}

/// `true` when `expr` mutates `local` — the expression-level sibling of
/// [`stmts_mutate_binding`], for a block's tail `result` value (which lives
/// outside `body.stmts`). A for-of body whose tail expression rewrites the
/// induction index (`idx = …` / `idx++` / `&idx`) breaks the same
/// exhaustive-cover proof `stmts_mutate_binding` guards, so it must reject
/// the elision just as a statement-position mutation does.
pub(super) fn expr_mutates_binding(expr: &HirExpr, binding: RootBinding) -> bool {
    let mut f = BindingMutationFinder {
        target: binding,
        found: false,
    };
    f.visit_expr(expr);
    f.found
}
