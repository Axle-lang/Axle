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
///   - is the target of an `Assign` whose value is **not** the literal
///     `true` (monotonicity holds only when the sole write a flag ever
///     receives is `flag = true`; a `false`, a dynamic boolean, or a
///     call result can drop the flag back to `false`), *or*
///   - is the target of any `Compound` assign (conservative — we
///     don't try to prove the result stays true), *or*
///   - appears under `AddrOf(Local(_))`.
///
/// Any of these disqualifies the local from the monotonic-flag
/// transform.
pub(super) struct ForbiddenLocals {
    forbidden: std::collections::HashSet<u32>,
    /// `true` when the scanned body contains a `HirExprKind::Lambda`.
    /// A lambda's body lives in `HirProgram.lambdas[id]`, NOT inline, so
    /// this walker never sees a `flag = false` hidden inside it. Closure
    /// capture by reference is rejected by codegen today, so a lambda
    /// cannot actually mutate the outer flag — but rather than rely on
    /// that downstream guarantee, the presence of any lambda makes every
    /// local non-monotonic (the candidate falls back to the un-optimised
    /// phi-shuffle path, iso-semantic). Should reference capture ever
    /// land, this stays sound by construction.
    has_lambda: bool,
}

impl ForbiddenLocals {
    pub(super) fn scan(body: &HirBlock) -> Self {
        let mut s = ForbiddenLocals {
            forbidden: std::collections::HashSet::new(),
            has_lambda: false,
        };
        s.visit_block(body);
        s
    }

    pub(super) fn contains(&self, id: LocalId) -> bool {
        // A lambda anywhere in the function disqualifies every local: its
        // body is out-of-line and could (under a future reference-capture
        // feature) reset the flag without this walker observing it.
        self.has_lambda || self.forbidden.contains(&id.0)
    }

    /// Test-only constructor: build the set directly from id lists.
    #[cfg(test)]
    pub(super) fn for_tests(false_assigned: &[u32], addr_taken: &[u32]) -> Self {
        let mut s = ForbiddenLocals {
            forbidden: std::collections::HashSet::new(),
            has_lambda: false,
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
                    // Monotone ⇔ the only write a flag is allowed to
                    // receive is the literal `true`. Any other value
                    // (`false`, a dynamic boolean, a call result) can
                    // flip the flag back to `false`, breaking the
                    // "once true, stays true" invariant the rewrite
                    // relies on — disqualify it.
                    if !matches!(value.kind, HirExprKind::BoolLiteral(true)) {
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
            // A lambda's body is stored out-of-line in `HirProgram.lambdas`,
            // so this inline walk cannot see a `flag = false` inside it.
            // Disqualify the whole function defensively (see `has_lambda`).
            HirExprKind::Lambda(_) => {
                self.has_lambda = true;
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
    // The rewrite hoists `then_block.result` into the loop body's
    // `result` (rewrite.rs). The body's own `result` was already
    // rejected above; accepting a non-empty `then_block.result` while
    // moving it would be an asymmetric promotion of a tail value the
    // detection otherwise refuses. A then-block that is an `if`
    // *statement* yields Unit anyway, so a present result is off-shape —
    // reject it.
    if if_stmt.then_block.result.is_some() {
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
