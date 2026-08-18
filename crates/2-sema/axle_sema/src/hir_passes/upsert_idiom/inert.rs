//! Which statements may sit between a lookup and its update.
//!
//! The rewrite carries a slot from the probe to the write, so anything between
//! the two that could **grow the container** invalidates it — and anything that
//! could reassign the receiver or the key would make the write address a
//! different container or a different entry.
//!
//! Both are ruled out by one positively-recognised shape: a statement is inert
//! when it mentions neither the receiver nor the key **and** contains nothing
//! that can transfer control. No call runs, so no mutator runs — including one
//! reached through an alias this pass never sees, which is what makes the rule
//! sound without an alias analysis. Everything not on the allowlist below is
//! refused, so a new HIR variant costs a fusion rather than a miscompile.
//!
//! Adjacency alone would have been simpler, and wrong for the case that
//! motivated the pass: `word_freq_topk` writes an `if (c == 0) { … }` between
//! its `getOrDefault` and its `put`, and the two statements in that arm touch
//! neither the map nor the key.

use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};
use axle_hir::{HirExpr, HirExprKind, HirLValue, HirStmt, HirStmtKind, LocalId};

/// Whether `stmt` may sit between the pair without changing what the fused form
/// computes.
pub(super) fn between(stmt: &HirStmt, receiver: LocalId, key: LocalId) -> bool {
    let mut scan = Scan {
        receiver,
        key,
        inert: true,
    };
    scan.visit_stmt(stmt);
    scan.inert
}

/// Clears [`Self::inert`] on the first thing it cannot vouch for, and keeps
/// walking — the answer is a conjunction, so an early exit would only save a
/// traversal of a statement that is already refused.
struct Scan {
    receiver: LocalId,
    key: LocalId,
    inert: bool,
}

impl HirVisit for Scan {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        // Declarations, expression statements and `if`s: shapes that compute and
        // branch. Every other kind — a loop, a `return`, a `throw`, a `try`, a
        // `free`, a `defer` — is refused rather than reasoned about. None of
        // them appears between a lookup and its update in the idiom this pass
        // targets, so naming them would be an argument written for no caller.
        match &stmt.kind {
            HirStmtKind::VariableDecl(_) | HirStmtKind::Expression(_) | HirStmtKind::If(_) => {}
            _ => self.inert = false,
        }
        walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        if !allowed(&expr.kind) || mentions(&expr.kind, self.receiver, self.key) {
            self.inert = false;
        }
        walk_hir_expr(self, expr);
    }
}

/// Whether `expr` may be evaluated with a slot already taken.
///
/// Asked of the update value, which the fused form computes after the probe. A
/// call there runs while the slot is carried and can reach the container through
/// an alias this pass never sees — the same hazard as a call *between* the two
/// statements, at a position the statement scan does not cover. Whether the
/// update may *read* the receiver is a different question, and
/// [`super::recognise`] asks it separately.
pub(super) fn computes_in_place(expr: &HirExpr) -> bool {
    let mut scan = CallFree { ok: true };
    scan.visit_expr(expr);
    scan.ok
}

/// Clears [`Self::ok`] on the first shape that could transfer control.
struct CallFree {
    ok: bool,
}

impl HirVisit for CallFree {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if !allowed(&expr.kind) {
            self.ok = false;
        }
        walk_hir_expr(self, expr);
    }
}

/// Whether an expression shape computes without transferring control.
///
/// A positive list: every allocation, call, `await`, closure and string
/// operation is absent from it, so each is refused. A variant added to
/// `HirExprKind` later is refused too, which is the direction that costs a
/// fusion instead of a stale slot.
fn allowed(kind: &HirExprKind) -> bool {
    matches!(
        kind,
        HirExprKind::IntLiteral(_)
            | HirExprKind::FloatLiteral(_)
            | HirExprKind::BoolLiteral(_)
            | HirExprKind::CharLiteral(_)
            | HirExprKind::NullLiteral
            | HirExprKind::Local(_)
            | HirExprKind::Param(_)
            | HirExprKind::SelfExpr
            | HirExprKind::Field(_)
            | HirExprKind::Index(_)
            | HirExprKind::ArrayLen(_)
            | HirExprKind::Cast(_)
            | HirExprKind::Unary(_)
            | HirExprKind::ArithBinary(_)
            | HirExprKind::CmpBinary(_)
            | HirExprKind::LogicBinary(_)
            | HirExprKind::BitBinary(_)
            | HirExprKind::Assign(_)
            | HirExprKind::Compound(_)
    )
}

/// Whether this node names the receiver or the key — as a read, or as the
/// target of a write.
///
/// The write side is what the read side cannot see: an `Assign` holds its target
/// in a [`HirLValue`], not in a child expression, so a walk that only looked at
/// `HirExprKind::Local` would miss `m = other;` sitting between the two.
fn mentions(kind: &HirExprKind, receiver: LocalId, key: LocalId) -> bool {
    let is_watched = |id: LocalId| id == receiver || id == key;
    match kind {
        HirExprKind::Local(id) => is_watched(*id),
        HirExprKind::Assign(a) => target_is_watched(&a.target, is_watched),
        HirExprKind::Compound(c) => target_is_watched(&c.target, is_watched),
        _ => false,
    }
}

/// Whether an assignment target is one of the two locals. Only a bare local
/// target can be one of them; a field or element write addresses storage
/// reached *through* an expression, and that expression is walked like any
/// other.
fn target_is_watched(target: &HirLValue, is_watched: impl Fn(LocalId) -> bool) -> bool {
    match target {
        HirLValue::Local(id) => is_watched(*id),
        _ => false,
    }
}
