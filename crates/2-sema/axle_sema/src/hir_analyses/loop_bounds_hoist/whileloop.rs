//! The `i = L; while (i < n) { …; i = i + step }` hoister.
//!
//! A counted `while` is a `for-of` in disguise; this recogniser proves the
//! equivalence, then reuses the shared body scan / commit. The init lives
//! in the enclosing block (not the `While` node), so the pass works on the
//! statement *sequence* and reads the loop's immediate predecessor.
//!
//! Every clause below is load-bearing for soundness — dropping any one
//! admits an out-of-bounds access:
//!
//!   * **Init** — the statement immediately before the loop is
//!     `i = L` / `let i = L` with `L` a non-negative literal (peeling a
//!     widening cast). Nothing runs between it and the loop, so `i = L >= 0`
//!     at entry.
//!   * **Condition** — `i < n` strictly (`i <= n` would admit `i == n`);
//!     `n` is the bound the precheck asserts `<= length`.
//!   * **Single trailing positive step** — the loop body's LAST statement
//!     is `i = i + c` / `i += c` / `i++` with `c` a positive literal, and
//!     `i` is written / address-taken NOWHERE else. So `i` only moves up
//!     (`i >= L >= 0`) and is unchanged from the guard until that step —
//!     every `arr[i]` in the body sees `i < n`. The body has no tail
//!     expression (which would run post-increment).

use axle_hir::decision::Blocker;
use axle_hir::visitor::{walk_hir_expr, walk_hir_lvalue, HirVisit};
use axle_hir::CompoundOp;
use axle_hir::{
    ArithOp, CmpOp, HirBlock, HirExpr, HirExprKind, HirLValue, HirStmt, HirStmtKind, HirWhileStmt,
    IncDecOp, LocalId, NodeIdAllocator,
};

use super::bound_invariance::bound_is_invariant;
use super::keys::nonneg_literal;
use super::scan::{commit_hoist, scan_body};
use super::verdict::loop_declined;

/// Try to hoist each counted `while` in a statement sequence.
pub(super) fn hoist_while_seq(stmts: &mut [HirStmt], ids: &mut NodeIdAllocator) {
    for idx in 1..stmts.len() {
        // The init must be the immediately-preceding statement.
        let Some(i) = nonneg_literal_init(&stmts[idx - 1]) else {
            continue;
        };
        // Validate the loop shape against `i` (immutable read); clone the
        // bound so nothing borrows `stmts[idx]` across the mutation below.
        let bound = match &stmts[idx].kind {
            HirStmtKind::While(w) => counted_bound(w, i),
            _ => None,
        };
        let Some(bound) = bound else {
            continue;
        };
        let HirStmtKind::While(w) = &mut stmts[idx].kind else {
            continue;
        };
        let facts = scan_body(i, &w.body);
        if let Some(relocator) = facts.relocator {
            loop_declined(&bound, Blocker::LoopContainsCall, relocator);
            continue;
        }
        if !bound_is_invariant(&bound, &facts.mutated) {
            loop_declined(
                &bound,
                Blocker::BoundNotLoopInvariant,
                "the body writes a place the condition's bound reads",
            );
            continue;
        }
        w.bounds_prechecks = commit_hoist(i, facts, &bound, &mut w.body, ids);
    }
}

/// The strict upper bound `n` of a counted `while (i < n)` whose body is a
/// valid single-step induction over `i`, or `None`.
fn counted_bound(w: &HirWhileStmt, i: LocalId) -> Option<HirExpr> {
    let bound = strict_less_bound(&w.condition, i)?;
    valid_induction(i, &w.body).then_some(bound)
}

/// `n` when `cond` is `i < n` (or the mirror `n > i`) with `i` the exact
/// induction local. Only the strict form — `i <= n` admits `i == n`.
fn strict_less_bound(cond: &HirExpr, i: LocalId) -> Option<HirExpr> {
    let HirExprKind::CmpBinary(cb) = &cond.kind else {
        return None;
    };
    match cb.op {
        CmpOp::Less if is_local(&cb.lhs, i) => Some((*cb.rhs).clone()),
        CmpOp::Greater if is_local(&cb.rhs, i) => Some((*cb.lhs).clone()),
        _ => None,
    }
}

/// The body advances `i` by a positive literal exactly once — as the last
/// thing it runs (its tail-expression result, or its last statement) — and
/// touches `i` no other way. Everything else (the "prefix") runs before the
/// step, so every `arr[i]` there sees the guard's `i < n` unchanged.
fn valid_induction(i: LocalId, body: &HirBlock) -> bool {
    // The step is the block's tail result if present (a trailing `i = i + 1`
    // without a semicolon lowers there), else its last statement.
    let (step, prefix): (&HirExpr, &[HirStmt]) = match &body.result {
        Some(result) => (result, &body.stmts[..]),
        None => match body.stmts.split_last() {
            Some((last, pre)) => match &last.kind {
                HirStmtKind::Expression(e) => (e, pre),
                _ => return false,
            },
            None => return false,
        },
    };
    if !is_positive_step(step, i) {
        return false;
    }
    // `i` must not be reassigned or address-taken before the step…
    let mut pre = LocalUse::new(i);
    for s in prefix {
        pre.visit_stmt(s);
    }
    if pre.wrote || pre.addr {
        return false;
    }
    // …and the step itself must not leak `&i` through its value.
    let mut step_use = LocalUse::new(i);
    step_use.visit_expr(step);
    !step_use.addr
}

/// `expr` is `i = i + c` / `i += c` / `i++` with `c` a positive literal.
fn is_positive_step(e: &HirExpr, i: LocalId) -> bool {
    match &e.kind {
        HirExprKind::Assign(a) => {
            is_lvalue_local(&a.target, i) && is_local_plus_pos_literal(&a.value, i)
        }
        HirExprKind::Compound(c) => {
            is_lvalue_local(&c.target, i)
                && matches!(c.op, CompoundOp::Arith(ArithOp::Add))
                && matches!(nonneg_literal(&c.value), Some(v) if v >= 1)
        }
        HirExprKind::IncDec(d) => {
            is_lvalue_local(&d.target, i) && matches!(d.op, IncDecOp::PostInc | IncDecOp::PreInc)
        }
        _ => false,
    }
}

/// `expr` is `i + c` or `c + i` with `c` a positive literal.
fn is_local_plus_pos_literal(expr: &HirExpr, i: LocalId) -> bool {
    let HirExprKind::ArithBinary(ab) = &expr.kind else {
        return false;
    };
    if !matches!(ab.op, ArithOp::Add) {
        return false;
    }
    let pos = |e: &HirExpr| matches!(nonneg_literal(e), Some(v) if v >= 1);
    (is_local(&ab.lhs, i) && pos(&ab.rhs)) || (is_local(&ab.rhs, i) && pos(&ab.lhs))
}

/// `stmt` is `let i = L` / `i = L` with `L` a non-negative literal;
/// returns `i`.
fn nonneg_literal_init(stmt: &HirStmt) -> Option<LocalId> {
    match &stmt.kind {
        HirStmtKind::VariableDecl(decl) => {
            let init = decl.init.as_ref()?;
            nonneg_literal(init).map(|_| decl.local)
        }
        HirStmtKind::Expression(e) => match &e.kind {
            HirExprKind::Assign(a) => match &a.target {
                HirLValue::Local(id) if nonneg_literal(&a.value).is_some() => Some(*id),
                _ => None,
            },
            _ => None,
        },
        _ => None,
    }
}

fn is_local(expr: &HirExpr, i: LocalId) -> bool {
    matches!(&expr.kind, HirExprKind::Local(id) if *id == i)
}

fn is_lvalue_local(lv: &HirLValue, i: LocalId) -> bool {
    matches!(lv, HirLValue::Local(id) if *id == i)
}

/// Detects any write to — or address-of — a single local, for the
/// "induction touched nowhere else" check.
struct LocalUse {
    target: LocalId,
    wrote: bool,
    addr: bool,
}

impl LocalUse {
    fn new(target: LocalId) -> Self {
        Self {
            target,
            wrote: false,
            addr: false,
        }
    }
}

impl HirVisit for LocalUse {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::AddrOf(inner) = &expr.kind {
            if is_local(inner, self.target) {
                self.addr = true;
            }
        }
        walk_hir_expr(self, expr);
    }

    fn visit_lvalue(&mut self, lvalue: &HirLValue) {
        if is_lvalue_local(lvalue, self.target) {
            self.wrote = true;
        }
        walk_hir_lvalue(self, lvalue);
    }
}

#[cfg(test)]
mod tests {
    use axle_ast::Mutability;

    use super::*;
    use axle_diagnostics::Span;
    use axle_hir::{
        HirArithBinary, HirAssignExpr, HirIncDecExpr, HirNodeId, HirType, HirVariableDecl,
    };

    fn nid() -> HirNodeId {
        HirNodeId::new(0)
    }
    fn i32expr(kind: HirExprKind) -> HirExpr {
        HirExpr::new(nid(), Span::dummy(), HirType::I32, kind)
    }
    fn local(id: u32) -> HirExpr {
        i32expr(HirExprKind::Local(LocalId::new(id)))
    }
    fn int(v: i128) -> HirExpr {
        i32expr(HirExprKind::IntLiteral(v))
    }
    fn assign_e(target: u32, value: HirExpr) -> HirExpr {
        i32expr(HirExprKind::Assign(HirAssignExpr {
            target: HirLValue::Local(LocalId::new(target)),
            value: Box::new(value),
        }))
    }
    fn assign(target: u32, value: HirExpr) -> HirStmt {
        HirStmt::new(
            HirStmtKind::Expression(assign_e(target, value)),
            Span::dummy(),
        )
    }
    fn add(lhs: HirExpr, rhs: HirExpr) -> HirExpr {
        i32expr(HirExprKind::ArithBinary(HirArithBinary {
            div: Default::default(),
            op: ArithOp::Add,
            lhs: Box::new(lhs),
            rhs: Box::new(rhs),
            unified_ty: HirType::I32,
            signedness: Default::default(),
        }))
    }
    fn incr_e(id: u32, op: IncDecOp) -> HirExpr {
        i32expr(HirExprKind::IncDec(HirIncDecExpr {
            target: HirLValue::Local(LocalId::new(id)),
            op,
        }))
    }

    #[test]
    fn init_recognises_let_and_assign_of_nonneg_literal() {
        let decl = HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(3),
                name: "i".into(),
                ty: HirType::I32,
                init: Some(int(0)),
                mutability: Mutability::Mutable,
            }),
            Span::dummy(),
        );
        assert_eq!(nonneg_literal_init(&decl), Some(LocalId::new(3)));
        assert_eq!(
            nonneg_literal_init(&assign(5, int(2))),
            Some(LocalId::new(5))
        );
        // Negative init is refused.
        assert_eq!(nonneg_literal_init(&assign(5, int(-1))), None);
    }

    #[test]
    fn positive_step_forms_accepted_others_refused() {
        let i = LocalId::new(1);
        assert!(is_positive_step(&assign_e(1, add(local(1), int(1))), i)); // i = i + 1
        assert!(is_positive_step(&assign_e(1, add(int(4), local(1))), i)); // i = 4 + i
        assert!(is_positive_step(&incr_e(1, IncDecOp::PostInc), i)); // i++
        assert!(!is_positive_step(&incr_e(1, IncDecOp::PostDec), i)); // i-- (down)
        assert!(!is_positive_step(&assign_e(1, add(local(1), int(0))), i)); // + 0
        assert!(!is_positive_step(&assign_e(1, local(2)), i)); // i = other
        assert!(!is_positive_step(&assign_e(2, add(local(2), int(1))), i)); // other var
    }

    #[test]
    fn induction_rejected_when_i_reassigned_before_step() {
        let i = LocalId::new(1);
        let body = HirBlock::new(
            vec![
                assign(1, int(5)),                // i = 5  (extra write)
                assign(1, add(local(1), int(1))), // i = i + 1 (step)
            ],
            Span::dummy(),
        );
        assert!(!valid_induction(i, &body));
    }

    #[test]
    fn induction_accepted_for_clean_counted_body() {
        let i = LocalId::new(1);
        // { sum = sum + 0; i = i + 1; }  — i touched only by the step.
        let body = HirBlock::new(
            vec![assign(9, int(0)), assign(1, add(local(1), int(1)))],
            Span::dummy(),
        );
        assert!(valid_induction(i, &body));
    }

    #[test]
    fn induction_rejected_when_step_not_last() {
        let i = LocalId::new(1);
        let body = HirBlock::new(
            vec![assign(1, add(local(1), int(1))), assign(9, int(0))],
            Span::dummy(),
        );
        assert!(!valid_induction(i, &body));
    }

    #[test]
    fn strict_less_only() {
        use axle_hir::HirCmpBinary;
        let cond_lt = i32expr(HirExprKind::CmpBinary(HirCmpBinary {
            op: CmpOp::Less,
            lhs: Box::new(local(1)),
            rhs: Box::new(local(2)),
            signedness: Default::default(),
            unified_ty: HirType::I32,
        }));
        assert!(strict_less_bound(&cond_lt, LocalId::new(1)).is_some());
        let cond_le = i32expr(HirExprKind::CmpBinary(HirCmpBinary {
            op: CmpOp::LessEq,
            lhs: Box::new(local(1)),
            rhs: Box::new(local(2)),
            signedness: Default::default(),
            unified_ty: HirType::I32,
        }));
        assert!(strict_less_bound(&cond_le, LocalId::new(1)).is_none());
    }
}
