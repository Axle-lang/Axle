//! Where a helper writes its growth, when it writes it itself.
//!
//! [`super::grow`] validates a grow-helper whose new capacity arrives as a
//! parameter: the caller passes `self.F * k`, and that argument is the evidence.
//! A helper that computes its own new capacity puts nothing on its interface,
//! so the evidence has to come from its body — and this module is that reading.
//!
//! Purely syntactic, and necessarily so: it runs as a program-wide pre-pass
//! configuring the solve, before any state exists to query. Every write to a
//! candidate local is checked, and one unrecognised write drops it — the
//! transfer that reads this concludes `F\' >= F`, and a single shrinking write
//! makes that false.

use std::collections::HashMap;

use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};
use axle_hir::{ArithOp, BitOp, HirExpr, HirExprKind, HirLValue};

use crate::hir_analyses::relational::grow::self_field;

/// Locals that start at a self field and only ever grow — `local index -> field`.
///
/// The evidence a helper carries when its new capacity is its own business:
/// `let newcap = self.cap;` then nothing but `newcap = newcap * k` (`k >= 1`)
/// or `newcap = newcap + c` (`c >= 0`). Every write is checked, so a single
/// unrecognised one drops the local — the transfer that reads this concludes
/// `F' >= F`, and one shrinking write makes that false.
///
/// Syntactic on purpose: it runs as a program-wide pre-pass that configures the
/// solve, before any state exists to query.
pub(super) fn monotone_locals(body: &axle_hir::HirBlock) -> HashMap<u32, u32> {
    struct W {
        /// A local still believed monotone, and the field it started from.
        from_field: HashMap<u32, u32>,
        /// A local disqualified by a write that is not a growth.
        broken: std::collections::HashSet<u32>,
    }
    impl W {
        fn note(&mut self, local: u32, rhs: &HirExpr) {
            // `let l = self.F` opens the candidate; anything else opening it is
            // not rooted in the field the transfer will replace.
            if let Some(field) = self_field(rhs) {
                if !self.broken.contains(&local) {
                    self.from_field.insert(local, field);
                    return;
                }
            }
            if !grows_local(local, rhs) {
                self.from_field.remove(&local);
                self.broken.insert(local);
            }
        }
    }
    impl HirVisit for W {
        fn visit_stmt(&mut self, stmt: &axle_hir::HirStmt) {
            if let axle_hir::HirStmtKind::VariableDecl(d) = &stmt.kind {
                if let Some(init) = &d.init {
                    self.note(d.local.0, init);
                }
            }
            // A floor clamp — `if (l < c) { l = c; }` — is `l = max(l, c)`, and a
            // maximum never decreases. Written as a bare assignment it is not
            // monotone (a constant may be smaller than the local), so the guard
            // is what makes it one, and reading the statement is the only way to
            // see it. Containers open their growth with one, to keep a first
            // allocation off zero.
            if let Some(local) = clamped_up(stmt) {
                let _ = local;
                return;
            }
            walk_hir_stmt(self, stmt);
        }
        fn visit_expr(&mut self, e: &HirExpr) {
            if let HirExprKind::Assign(a) = &e.kind {
                if let HirLValue::Local(l) = &a.target {
                    self.note(l.0, &a.value);
                }
            }
            walk_hir_expr(self, e);
        }
    }
    let mut w = W {
        from_field: HashMap::new(),
        broken: std::collections::HashSet::new(),
    };
    w.visit_block(body);
    w.from_field
}

/// `local = local * k` (`k >= 1`), `local << j` (`j >= 0`) or `local + c`
/// (`c >= 0`) — a write that cannot decrease the local.
fn grows_local(local: u32, rhs: &HirExpr) -> bool {
    let is_local = |e: &HirExpr| matches!(&e.kind, HirExprKind::Local(l) if l.0 == local);
    let literal_at_least =
        |e: &HirExpr, least: i64| matches!(&e.kind, HirExprKind::IntLiteral(k) if *k >= least);
    match &rhs.kind {
        HirExprKind::ArithBinary(b) => match b.op {
            ArithOp::Mul => {
                (is_local(&b.lhs) && literal_at_least(&b.rhs, 1))
                    || (is_local(&b.rhs) && literal_at_least(&b.lhs, 1))
            }
            ArithOp::Add => {
                (is_local(&b.lhs) && literal_at_least(&b.rhs, 0))
                    || (is_local(&b.rhs) && literal_at_least(&b.lhs, 0))
            }
            _ => false,
        },
        HirExprKind::BitBinary(b) if matches!(b.op, BitOp::Shl) => {
            is_local(&b.lhs) && literal_at_least(&b.rhs, 0)
        }
        _ => false,
    }
}

/// The local a floor clamp `if (l < c) { l = c; }` raises, or `None`.
///
/// Recognised as a statement, not an expression: the write `l = c` is monotone
/// only because the guard says `l` is below `c`. There must be no `else` — an
/// alternative branch could write anything — and the body must be exactly that
/// one assignment.
fn clamped_up(stmt: &axle_hir::HirStmt) -> Option<u32> {
    let axle_hir::HirStmtKind::If(f) = &stmt.kind else {
        return None;
    };
    if f.else_arm.is_some() {
        return None;
    }
    let HirExprKind::CmpBinary(cmp) = &f.condition.kind else {
        return None;
    };
    let (HirExprKind::Local(l), HirExprKind::IntLiteral(bound)) = (&cmp.lhs.kind, &cmp.rhs.kind)
    else {
        return None;
    };
    if !matches!(cmp.op, axle_hir::CmpOp::Less | axle_hir::CmpOp::LessEq) {
        return None;
    }
    // The one write the branch performs. Sema parks a block's last statement in
    // `result`, so a one-statement branch is spelled either way and reading only
    // `stmts` sees an empty body — the shape a container's floor clamp always
    // takes.
    let only = match (f.then_block.stmts.as_slice(), &f.then_block.result) {
        ([], Some(tail)) => tail,
        ([one], None) => match &one.kind {
            axle_hir::HirStmtKind::Expression(e) => e,
            _ => return None,
        },
        _ => return None,
    };
    let HirExprKind::Assign(a) = &only.kind else {
        return None;
    };
    match (&a.target, &a.value.kind) {
        (HirLValue::Local(t), HirExprKind::IntLiteral(c)) if t.0 == l.0 && c == bound => Some(l.0),
        _ => None,
    }
}
