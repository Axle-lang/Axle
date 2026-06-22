//! Pattern detection for the monotonic-flag → `break` rewrite.
//!
//! Read-only walkers and matchers that decide whether a `for-of` body
//! matches the `if (!flag) { …; flag = true; }` shape on a flag
//! that's never reset to `false` and never address-of'd. Everything
//! here is pure — no HIR mutation.

use axle_hir::visitor::{walk_hir_expr, HirVisit};
use axle_hir::{
    HirAssignExpr, HirBlock, HirExpr, HirExprKind, HirIfStmt, HirLValue, HirStmtKind, HirType,
    HirUnaryExpr, LocalId, UnaryOp,
};

/// Walks the function body once and records every `LocalId` that:
///
///   - is the target of `Assign(BoolLiteral(false))`, *or*
///   - is the target of any `Compound` assign (conservative — we
///     don't try to prove the result stays true), *or*
///   - appears under `AddrOf(Local(_))`.
///
/// Any of these disqualifies the local from the monotonic-flag
/// transform.
pub(super) struct ForbiddenLocals {
    forbidden: std::collections::HashSet<u32>,
}

impl ForbiddenLocals {
    pub(super) fn scan(body: &HirBlock) -> Self {
        let mut s = ForbiddenLocals {
            forbidden: std::collections::HashSet::new(),
        };
        s.visit_block(body);
        s
    }

    pub(super) fn contains(&self, id: LocalId) -> bool {
        self.forbidden.contains(&id.0)
    }

    /// Test-only constructor: build the set directly from id lists.
    #[cfg(test)]
    pub(super) fn for_tests(false_assigned: &[u32], addr_taken: &[u32]) -> Self {
        let mut s = ForbiddenLocals {
            forbidden: std::collections::HashSet::new(),
        };
        for id in false_assigned.iter().chain(addr_taken.iter()) {
            s.forbidden.insert(*id);
        }
        s
    }
}

impl HirVisit for ForbiddenLocals {
    fn visit_expr(&mut self, expr: &HirExpr) {
        match &expr.kind {
            HirExprKind::Assign(HirAssignExpr { target, value }) => {
                if let Some(id) = target.as_local() {
                    if matches!(value.kind, HirExprKind::BoolLiteral(false)) {
                        self.forbidden.insert(id.0);
                    }
                }
                walk_hir_expr(self, expr);
            }
            HirExprKind::Compound(c) => {
                if let Some(id) = c.target.as_local() {
                    self.forbidden.insert(id.0);
                }
                walk_hir_expr(self, expr);
            }
            HirExprKind::AddrOf(inner) => {
                if let HirExprKind::Local(id) = &inner.kind {
                    self.forbidden.insert(id.0);
                }
                walk_hir_expr(self, expr);
            }
            _ => walk_hir_expr(self, expr),
        }
    }
}

/// Returns `Some(flag_id)` when `body` matches the
/// `if (Unary(LogicalNot, Local(flag))) { … }` shape with a flag
/// that's monotonic across the function (per `forbidden`). `None`
/// otherwise.
pub(super) fn detect_monotonic_flag_pattern(
    body: &HirBlock,
    forbidden: &ForbiddenLocals,
) -> Option<LocalId> {
    if body.stmts.len() != 1 || body.result.is_some() {
        return None;
    }
    let HirStmtKind::Expression(_) = &body.stmts[0].kind else {
        // The wrapper is an `if` statement, kept as `HirStmtKind::If`
        // (the HIR has no expression-level `if`; a value-position `if`
        // lowers to `Ternary`), so we look at the statement kind.
        let HirStmtKind::If(if_stmt) = &body.stmts[0].kind else {
            return None;
        };
        return detect_from_if_stmt(if_stmt, forbidden);
    };
    None
}

fn detect_from_if_stmt(if_stmt: &HirIfStmt, forbidden: &ForbiddenLocals) -> Option<LocalId> {
    if if_stmt.else_block.is_some() || if_stmt.else_if.is_some() {
        return None;
    }
    // Condition: Unary(LogicalNot, Local(flag))
    let HirExprKind::Unary(HirUnaryExpr { op, operand }) = &if_stmt.condition.kind else {
        return None;
    };
    if !matches!(op, UnaryOp::LogicalNot) {
        return None;
    }
    let HirExprKind::Local(flag_id) = &operand.kind else {
        return None;
    };
    if !matches!(operand.ty, HirType::Bool) {
        return None;
    }
    if forbidden.contains(*flag_id) {
        return None;
    }
    // Sanity: the then_block must contain at least one assignment
    // setting the flag to `true`. Otherwise the flag never flips and
    // the break is dead code (still correct but no perf gain — skip
    // to keep the IR tidy).
    if !then_assigns_true(&if_stmt.then_block, *flag_id) {
        return None;
    }
    Some(*flag_id)
}

/// `true` when `block` contains a statement that assigns
/// `BoolLiteral(true)` to `Local(flag)` somewhere in its (recursively
/// reachable) body. Bails on the first hit.
fn then_assigns_true(block: &HirBlock, flag: LocalId) -> bool {
    let mut walker = AssignTrueFinder { flag, found: false };
    walker.visit_block(block);
    walker.found
}

struct AssignTrueFinder {
    flag: LocalId,
    found: bool,
}

impl HirVisit for AssignTrueFinder {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if self.found {
            return;
        }
        if let HirExprKind::Assign(HirAssignExpr {
            target: HirLValue::Local(id),
            value,
        }) = &expr.kind
        {
            if *id == self.flag && matches!(value.kind, HirExprKind::BoolLiteral(true)) {
                self.found = true;
                return;
            }
        }
        walk_hir_expr(self, expr);
    }
}
