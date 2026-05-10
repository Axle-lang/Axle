//! `for-of` early-exit recognition for monotonic-flag patterns.
//!
//! The Mandelbrot inner kernel — and any escape-style fixed-trip
//! loop — produces this shape:
//!
//! ```text
//! let escaped : boolean = false;
//! for (iter of 0..N) {
//!     if (!escaped) {
//!         …
//!         if (cond) { escaped = true; }
//!         …
//!     }
//! }
//! ```
//!
//! Once `escaped` flips to `true` the loop body becomes a no-op, but
//! the loop still spends `N - escape_iter` iterations propagating
//! identical phi values through the back-edge. Modern OoO cores
//! pipeline these "shuffle iters" cheaply, but they're still wasted
//! cycles — on `mandelbrot.axle` (16 M pixels × avg n=7.6 → ~42 wasted
//! iters/pixel × ~2 cycles each ≈ 85 ms at 4 GHz, ~30 % of the
//! current 314 ms wall-clock).
//!
//! LLVM doesn't transform `for { if !flag: … }` to its `break`-form
//! equivalent because the bodies have different semantics in the
//! general case (a body holding side effects *outside* the
//! `if (!flag)` guard would observe different behaviour after the
//! flag flips). The transform is sound only when the body is
//! **wholly** wrapped in the `if (!flag) { … }` guard, which
//! recognising that requires a HIR-level pattern match.
//!
//! ## Soundness gates
//!
//! For each candidate `for-of`:
//!
//!   1. Body has exactly one statement: an `if (Unary(LogicalNot,
//!      Local(flag))) { then } else <none>`. No `else` / `else_if`.
//!      No trailing `result` expression.
//!   2. `flag` is a local of type `Bool`.
//!   3. `flag` is **never** assigned `BoolLiteral(false)` anywhere in
//!      the function — once `true`, stays `true` (monotonic). The
//!      initial `let flag = false` is a `VariableDecl`, not an
//!      `Assign`, and is therefore exempt from the scan.
//!   4. `flag` is not address-of'd (`AddrOf(Local(flag))`) anywhere.
//!      Without this guard a foreign function could observe the
//!      flag mid-mutation.
//!
//! ## Rewrite
//!
//! When the gates pass, the body becomes:
//!
//! ```text
//! for (iter of 0..N) {
//!     if (flag) { break; }
//!     <inner stmts hoisted out of the if(!flag) wrapper>
//! }
//! ```
//!
//! The inner statements run identically up to and including the
//! iteration that flips the flag — every variable they assign keeps
//! its final value. Subsequent iterations exit at the new top check
//! instead of cycling through the wasted phi shuffle.
//!
//! ## Pass ordering
//!
//! Runs **before** `slot_class` so the rewritten body has its phi
//! shape settled before the slot annotator looks at it. Runs after
//! the existing peephole / DCE / inline_trivial passes so a
//! constant-folded predicate isn't visible as `Unary(LogicalNot, …)`
//! at this stage.

use axle_diagnostics::{Span, SyntheticReason};
use axle_hir::visitor::{walk_hir_block_mut, walk_hir_expr, HirVisit, HirVisitMut};
use axle_hir::{
    HirAssignExpr, HirBlock, HirExpr, HirExprKind, HirFunction, HirIfStmt, HirLValue, HirNodeId,
    HirProgram, HirStmt, HirStmtKind, HirType, HirUnaryExpr, LocalId, UnaryOp,
};

/// Public entry: walk every function in `program` and apply the
/// monotonic-flag → break transform in place.
pub fn run(program: &mut HirProgram) {
    let mut next_id = program.next_node_id;
    for f in &mut program.functions {
        if f.is_native {
            continue;
        }
        process_function(f, &mut next_id);
    }
    program.next_node_id = next_id;
}

fn process_function(f: &mut HirFunction, next_id: &mut u32) {
    // First scan: collect every local that is assigned `false` or
    // `&`-taken anywhere in the function. Those are *non*-monotonic
    // and disqualified.
    let scanner = ForbiddenLocals::scan(&f.body);
    let mut rewriter = Rewriter {
        forbidden: &scanner,
        next_id,
    };
    rewriter.visit_block(&mut f.body);
}

/// Walks the function body once and records every `LocalId` that:
///
///   - is the target of `Assign(BoolLiteral(false))`, *or*
///   - appears under `AddrOf(Local(_))`.
///
/// Either disqualifies the local from the monotonic-flag transform.
struct ForbiddenLocals {
    forbidden: std::collections::HashSet<u32>,
}

impl ForbiddenLocals {
    fn scan(body: &HirBlock) -> Self {
        let mut s = ForbiddenLocals {
            forbidden: std::collections::HashSet::new(),
        };
        s.visit_block(body);
        s
    }

    fn contains(&self, id: LocalId) -> bool {
        self.forbidden.contains(&id.0)
    }
}

impl HirVisit for ForbiddenLocals {
    fn visit_expr(&mut self, expr: &HirExpr) {
        match &expr.kind {
            HirExprKind::Assign(HirAssignExpr { target, value }) => {
                if let HirLValue::Local(id) = target {
                    if matches!(value.kind, HirExprKind::BoolLiteral(false)) {
                        self.forbidden.insert(id.0);
                    }
                }
                walk_hir_expr(self, expr);
            }
            HirExprKind::Compound(c) => {
                if let HirLValue::Local(id) = &c.target {
                    // Compound assign on a local is conservative —
                    // we don't try to prove the result stays true.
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

struct Rewriter<'a> {
    forbidden: &'a ForbiddenLocals,
    next_id: &'a mut u32,
}

impl<'a> Rewriter<'a> {
    fn mint(&mut self) -> HirNodeId {
        let id = HirNodeId::new(*self.next_id);
        *self.next_id += 1;
        id
    }
}

impl<'a> HirVisitMut for Rewriter<'a> {
    fn visit_stmt(&mut self, stmt: &mut HirStmt) {
        // Recurse first so nested for-ofs (Mandelbrot has three
        // levels: y / x / iter) are considered.
        walk_hir_block_recursing(self, stmt);

        // Only ForOf and ForIn carry the canonical iter induction +
        // body shape we recognise. ForLoop (C-style `for(;;)`) has a
        // different structure that this transform doesn't target.
        let body = match &mut stmt.kind {
            HirStmtKind::ForOf(f) => &mut f.body,
            HirStmtKind::ForIn(f) => &mut f.body,
            _ => return,
        };
        let Some(flag_id) = detect_monotonic_flag_pattern(body, self.forbidden) else {
            return;
        };
        rewrite_body_with_break(body, flag_id, self);
    }
}

/// Manual sub-walk that recurses into nested blocks but stops at
/// for-of / for-in / for-loop boundaries — those get handled by the
/// outer `visit_stmt` invocation, which is where the rewrite fires.
fn walk_hir_block_recursing(rw: &mut Rewriter<'_>, stmt: &mut HirStmt) {
    match &mut stmt.kind {
        HirStmtKind::ForOf(f) => walk_hir_block_mut(rw, &mut f.body),
        HirStmtKind::ForIn(f) => walk_hir_block_mut(rw, &mut f.body),
        HirStmtKind::ForLoop(f) => walk_hir_block_mut(rw, &mut f.body),
        HirStmtKind::While(w) => walk_hir_block_mut(rw, &mut w.body),
        HirStmtKind::DoWhile(d) => walk_hir_block_mut(rw, &mut d.body),
        HirStmtKind::If(i) => {
            walk_hir_block_mut(rw, &mut i.then_block);
            if let Some(eb) = &mut i.else_block {
                walk_hir_block_mut(rw, eb);
            }
            if let Some(elif) = &mut i.else_if {
                rw.visit_stmt(elif);
            }
        }
        HirStmtKind::Block(b) => walk_hir_block_mut(rw, b),
        _ => {}
    }
}

/// Returns `Some(flag_id)` when `body` matches the
/// `if (Unary(LogicalNot, Local(flag))) { … }` shape with a flag
/// that's monotonic across the function (per `forbidden`). `None`
/// otherwise.
fn detect_monotonic_flag_pattern(body: &HirBlock, forbidden: &ForbiddenLocals) -> Option<LocalId> {
    if body.stmts.len() != 1 || body.result.is_some() {
        return None;
    }
    let HirStmtKind::Expression(_) = &body.stmts[0].kind else {
        // The wrapper is an `if` statement — not an `Expression(If)`.
        // axle's HIR keeps `if-as-statement` as `HirStmtKind::If`,
        // not `Expression(HirExprKind::If)`, so we look there.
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

/// Replace `body = [If(!flag, then, None, None)]` with
/// `body = [If(flag, [Break], None, None), …then.stmts]`.
fn rewrite_body_with_break(body: &mut HirBlock, flag: LocalId, rw: &mut Rewriter<'_>) {
    // `body.stmts` has exactly one If stmt. Take it and decompose.
    let if_stmt = body.stmts.remove(0);
    let HirStmtKind::If(if_payload) = if_stmt.kind else {
        // `detect_monotonic_flag_pattern` filtered for `If`; this
        // branch is unreachable. Restore the stmt and bail to be
        // defensive — surfaces no regression in pathological HIR.
        body.stmts
            .insert(0, HirStmt::new(if_stmt.kind, if_stmt.span));
        return;
    };
    let span = if_stmt.span;

    // Build the new break-check stmt: `if (flag) { break; }`.
    let break_check = build_break_check(flag, span, rw);

    // Hoist the original then-block's statements into the for body.
    let then_block = if_payload.then_block;

    let mut new_stmts = Vec::with_capacity(1 + then_block.stmts.len());
    new_stmts.push(break_check);
    new_stmts.extend(then_block.stmts);
    body.stmts = new_stmts;
    body.result = then_block.result;
}

/// Build `if (Local(flag)) { break; }` as a fresh `HirStmt`.
fn build_break_check(flag: LocalId, src_span: Span, rw: &mut Rewriter<'_>) -> HirStmt {
    let span = Span::Inherited {
        from: src_span.primary(),
        reason: SyntheticReason::StrengthReduce,
    };
    let cond = HirExpr::new(rw.mint(), span, HirType::Bool, HirExprKind::Local(flag));
    let break_stmt = HirStmt::new(HirStmtKind::Break, span);
    let then_block = HirBlock::new(vec![break_stmt], span);
    let if_payload = HirIfStmt {
        condition: cond,
        then_block,
        else_block: None,
        else_if: None,
    };
    HirStmt::new(HirStmtKind::If(if_payload), span)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_hir::HirAssignExpr;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn local_expr(id: u32, ty: HirType) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            ty,
            HirExprKind::Local(LocalId::new(id)),
        )
    }

    fn bool_lit(v: bool) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::Bool,
            HirExprKind::BoolLiteral(v),
        )
    }

    fn assign(target: u32, value: HirExpr) -> HirStmt {
        HirStmt::new(
            HirStmtKind::Expression(HirExpr::new(
                HirNodeId::new(0),
                sp(),
                HirType::Unit,
                HirExprKind::Assign(HirAssignExpr {
                    target: HirLValue::Local(LocalId::new(target)),
                    value: Box::new(value),
                }),
            )),
            sp(),
        )
    }

    fn not_local(id: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::Bool,
            HirExprKind::Unary(HirUnaryExpr {
                op: UnaryOp::LogicalNot,
                operand: Box::new(local_expr(id, HirType::Bool)),
            }),
        )
    }

    fn forbidden_set(false_assigned: &[u32], addr_taken: &[u32]) -> ForbiddenLocals {
        let mut s = ForbiddenLocals {
            forbidden: std::collections::HashSet::new(),
        };
        for id in false_assigned.iter().chain(addr_taken.iter()) {
            s.forbidden.insert(*id);
        }
        s
    }

    /// `for-of` body = `if (!flag) { flag = true; }` — canonical
    /// pattern, must trigger.
    #[test]
    fn detects_canonical_pattern() {
        let then_block = HirBlock::new(vec![assign(0, bool_lit(true))], sp());
        let if_stmt = HirIfStmt {
            condition: not_local(0),
            then_block,
            else_block: None,
            else_if: None,
        };
        let body = HirBlock::new(vec![HirStmt::new(HirStmtKind::If(if_stmt), sp())], sp());
        let f = forbidden_set(&[], &[]);
        assert_eq!(
            detect_monotonic_flag_pattern(&body, &f),
            Some(LocalId::new(0))
        );
    }

    /// `for-of` body has an `else` arm — disqualifies (non-monotonic
    /// shape).
    #[test]
    fn rejects_if_with_else() {
        let then_block = HirBlock::new(vec![assign(0, bool_lit(true))], sp());
        let else_block = Some(HirBlock::new(vec![], sp()));
        let if_stmt = HirIfStmt {
            condition: not_local(0),
            then_block,
            else_block,
            else_if: None,
        };
        let body = HirBlock::new(vec![HirStmt::new(HirStmtKind::If(if_stmt), sp())], sp());
        let f = forbidden_set(&[], &[]);
        assert_eq!(detect_monotonic_flag_pattern(&body, &f), None);
    }

    /// `for-of` body = two statements — disqualifies (extra side
    /// effects after the if-wrapper).
    #[test]
    fn rejects_body_with_extra_stmts() {
        let then_block = HirBlock::new(vec![assign(0, bool_lit(true))], sp());
        let if_stmt = HirIfStmt {
            condition: not_local(0),
            then_block,
            else_block: None,
            else_if: None,
        };
        let body = HirBlock::new(
            vec![
                HirStmt::new(HirStmtKind::If(if_stmt), sp()),
                assign(1, bool_lit(false)),
            ],
            sp(),
        );
        let f = forbidden_set(&[], &[]);
        assert_eq!(detect_monotonic_flag_pattern(&body, &f), None);
    }

    /// `flag` is in the forbidden set (assigned `false` somewhere) —
    /// rejected.
    #[test]
    fn rejects_when_flag_reassigned_false() {
        let then_block = HirBlock::new(vec![assign(0, bool_lit(true))], sp());
        let if_stmt = HirIfStmt {
            condition: not_local(0),
            then_block,
            else_block: None,
            else_if: None,
        };
        let body = HirBlock::new(vec![HirStmt::new(HirStmtKind::If(if_stmt), sp())], sp());
        let f = forbidden_set(&[0], &[]); // local 0 was assigned false
        assert_eq!(detect_monotonic_flag_pattern(&body, &f), None);
    }

    /// Flag never flipped to `true` inside `then_block` — rejected
    /// (loop wouldn't escape, break is dead).
    #[test]
    fn rejects_when_flag_never_set_true() {
        let then_block = HirBlock::new(vec![assign(1, bool_lit(true))], sp());
        let if_stmt = HirIfStmt {
            condition: not_local(0),
            then_block,
            else_block: None,
            else_if: None,
        };
        let body = HirBlock::new(vec![HirStmt::new(HirStmtKind::If(if_stmt), sp())], sp());
        let f = forbidden_set(&[], &[]);
        assert_eq!(detect_monotonic_flag_pattern(&body, &f), None);
    }
}
