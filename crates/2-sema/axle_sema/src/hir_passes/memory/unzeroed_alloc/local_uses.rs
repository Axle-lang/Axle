//! `LocalId` reference scanner shared by the unzeroed-alloc detection
//! gates. Rides `HirVisit` so every HIR variant is covered without
//! re-implementing walker logic here.

use axle_hir::visitor::{self, HirVisit};
use axle_hir::{HirBlock, HirExpr, HirExprKind, HirLValue, HirStmt, HirStmtKind, LocalId, ParamId};

/// A scalar a fill loop's bound or induction is read from: a local, or a
/// parameter of the enclosing function.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Binding {
    /// A local binding of the function body.
    Local(LocalId),
    /// A parameter of the function.
    Param(ParamId),
}

impl Binding {
    /// Whether the function takes this binding's address, so a store through a
    /// pointer can change it where no statement names it.
    pub(super) fn is_address_taken(
        self,
        taken: &axle_hir_facts::place::addr_taken::AddressTaken,
    ) -> bool {
        match self {
            Binding::Local(id) => taken.locals.contains(&id),
            Binding::Param(id) => taken.params.contains(&id),
        }
    }

    /// The binding `expr` reads bare, or `None` for any other expression.
    pub(super) fn read_by(expr: &HirExpr) -> Option<Self> {
        match &expr.kind {
            HirExprKind::Local(id) => Some(Self::Local(*id)),
            HirExprKind::Param(id) => Some(Self::Param(*id)),
            _ => None,
        }
    }
}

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
    target: Binding,
    found: bool,
}

impl BindingMutationFinder {
    /// `true` when `lvalue` writes through `target` at its root —
    /// `target = …`, `target[..] = …`, `target.f = …` all root on
    /// the same binding, so any of them mutating the induction variable or the
    /// count invalidates the exhaustive-cover proof.
    fn lvalue_roots_on_target(&self, lvalue: &HirLValue) -> bool {
        match lvalue {
            HirLValue::Local(id) => self.target == Binding::Local(*id),
            HirLValue::Param(id) => self.target == Binding::Param(*id),
            HirLValue::Index { receiver, .. } | HirLValue::Field { receiver, .. } => {
                Binding::read_by(receiver) == Some(self.target)
            }
            HirLValue::Deref(_) | HirLValue::Error => false,
        }
    }
}

impl HirVisit for BindingMutationFinder {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if self.found {
            return;
        }
        match &expr.kind {
            HirExprKind::Assign(a) if self.lvalue_roots_on_target(&a.target) => {
                self.found = true;
                return;
            }
            HirExprKind::Compound(c) if self.lvalue_roots_on_target(&c.target) => {
                self.found = true;
                return;
            }
            HirExprKind::IncDec(d) if self.lvalue_roots_on_target(&d.target) => {
                self.found = true;
                return;
            }
            HirExprKind::AddrOf(inner) => {
                if Binding::read_by(inner) == Some(self.target) {
                    self.found = true;
                    return;
                }
            }
            _ => {}
        }
        visitor::walk_hir_expr(self, expr);
    }
}

/// `true` when any statement in `stmts` mutates `local` (assigns to it,
/// compound-assigns, increments/decrements, or takes its address). Used
/// to reject a fill loop whose induction variable is rewritten inside
/// the body: with the index mutated, the `0..N` range cannot prove each
/// index is visited exactly once, so the zero-fill must be retained.
pub(super) fn stmts_mutate_binding(stmts: &[HirStmt], binding: Binding) -> bool {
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

/// `true` when `expr` mutates `local` — the expression-level sibling of
/// [`stmts_mutate_binding`], for a block's tail `result` value (which lives
/// outside `body.stmts`). A for-of body whose tail expression rewrites the
/// induction index (`idx = …` / `idx++` / `&idx`) breaks the same
/// exhaustive-cover proof `stmts_mutate_binding` guards, so it must reject
/// the elision just as a statement-position mutation does.
pub(super) fn expr_mutates_binding(expr: &HirExpr, binding: Binding) -> bool {
    let mut f = BindingMutationFinder {
        target: binding,
        found: false,
    };
    f.visit_expr(expr);
    f.found
}
