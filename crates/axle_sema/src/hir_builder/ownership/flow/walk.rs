//! Recursive walker — drives the lattice through statements and
//! expressions. Branch joins (`if` / `Switch` / `Ternary`) clone
//! the state per arm and `meet` the results; loop bodies iterate
//! to fixpoint with a hard cap of 8 turns.

use super::diagnostics::{apply_call_consume, apply_lvalue_write, check_readable, key_of};
use super::state::{dedupe_errors_from, BindingKey, BindingState, State};
use super::tracker::Tracker;
use axle_hir::{HirBlock, HirExpr, HirExprKind, HirStmt, HirStmtKind};

pub(crate) fn walk_block(t: &mut Tracker<'_>, block: &HirBlock, state: &mut State) {
    for s in &block.stmts {
        walk_stmt(t, s, state);
    }
    if let Some(result) = &block.result {
        walk_expr(t, result, state);
    }
}

/// Audit P5 Tâche H: walk a loop body to fixpoint.
///
/// Walking once with the entry state misses any binding that gets
/// consumed during iteration N and read on iteration N+1
/// (`while (cond) { consume(p); }` would let the second iteration's
/// read of `p` slip through silently). The fix iterates until the
/// state ceases to change — bindings that diverge across iterations
/// settle into `MaybeConsumed` via `meet`, which the existing
/// diagnostic path already flags.
///
/// Hard cap of `MAX_LOOP_ITERS = 8` so a malformed lattice can
/// never spin the analyser. The lattice has 6 reachable states per
/// binding, so 8 iterations is enough for any realistic program;
/// hitting the cap silently widens to the last computed state
/// (still sound — never UB).
///
/// **Diagnostic dedup**: a use-after-free inside the body fires
/// the same `(code, span)` once per iteration. We snapshot
/// `errors.len()` before iterating and dedupe the new tail by
/// `(code, span)` after convergence — keeps the user-facing
/// output to one diagnostic per real source location regardless
/// of how many iterations the lattice took to settle.
fn walk_loop_body_fixpoint(t: &mut Tracker<'_>, body: &HirBlock, state: &mut State) {
    const MAX_LOOP_ITERS: u32 = 8;
    let errors_before = t.errors.len();
    for _ in 0..MAX_LOOP_ITERS {
        let prev = state.clone();
        walk_block(t, body, state);
        // Branch-join the post-body state with the entry state, so
        // bindings that disagree across iterations widen to
        // `MaybeConsumed` (or `Dropped` / etc., per `meet`).
        *state = state.meet(&prev);
        if *state == prev {
            break;
        }
    }
    dedupe_errors_from(t.errors, errors_before);
}

fn walk_stmt(t: &mut Tracker<'_>, stmt: &HirStmt, state: &mut State) {
    match &stmt.kind {
        HirStmtKind::VariableDecl(v) => {
            if let Some(init) = &v.init {
                walk_expr(t, init, state);
            }
            state.set(BindingKey::Local(v.local.0), BindingState::LiveOwned);
        }
        HirStmtKind::Expression(e) => walk_expr(t, e, state),
        HirStmtKind::Return(Some(e)) => walk_expr(t, e, state),
        HirStmtKind::Return(None) => {}
        HirStmtKind::Free(target) => {
            walk_expr(t, target, state);
            if let Some(key) = key_of(target) {
                state.set(key, BindingState::Dropped { at: stmt.span });
            }
        }
        HirStmtKind::If(i) => {
            walk_expr(t, &i.condition, state);
            let mut then_state = state.clone();
            walk_block(t, &i.then_block, &mut then_state);
            let mut else_state = state.clone();
            if let Some(b) = &i.else_block {
                walk_block(t, b, &mut else_state);
            } else if let Some(ei) = &i.else_if {
                walk_stmt(t, ei, &mut else_state);
            }
            *state = then_state.meet(&else_state);
        }
        HirStmtKind::While(w) => {
            walk_expr(t, &w.condition, state);
            walk_loop_body_fixpoint(t, &w.body, state);
        }
        HirStmtKind::DoWhile(dw) => {
            walk_loop_body_fixpoint(t, &dw.body, state);
            walk_expr(t, &dw.condition, state);
        }
        HirStmtKind::ForLoop(fl) => {
            if let Some(init) = &fl.init {
                walk_stmt(t, init, state);
            }
            if let Some(c) = &fl.condition {
                walk_expr(t, c, state);
            }
            if let Some(u) = &fl.update {
                walk_expr(t, u, state);
            }
            walk_loop_body_fixpoint(t, &fl.body, state);
        }
        HirStmtKind::ForOf(fo) => {
            walk_expr(t, &fo.iterable, state);
            walk_loop_body_fixpoint(t, &fo.body, state);
        }
        HirStmtKind::ForIn(fi) => {
            walk_expr(t, &fi.iterable, state);
            walk_loop_body_fixpoint(t, &fi.body, state);
        }
        HirStmtKind::Switch(sw) => {
            walk_expr(t, &sw.value, state);
            *state = walk_switch_branches(t, sw, state.clone());
        }
        HirStmtKind::Block(b) => walk_block(t, b, state),
        // try/catch and other constructs — walk children without
        // tracking exception flow; out of scope for the minimal
        // tracker.
        _ => {}
    }
}

/// Walk every case + the default of a `switch` from a clone of
/// the entry state, then fold the post-arm states via `meet`.
/// Extracted from `walk_stmt` to keep that match short.
fn walk_switch_branches(t: &mut Tracker<'_>, sw: &axle_hir::HirSwitchStmt, entry: State) -> State {
    let mut merged: Option<State> = None;
    for c in &sw.cases {
        let mut s = entry.clone();
        walk_block(t, &c.body, &mut s);
        merged = Some(match merged {
            None => s,
            Some(m) => m.meet(&s),
        });
    }
    if let Some(d) = &sw.default {
        let mut s = entry.clone();
        walk_block(t, d, &mut s);
        merged = Some(match merged {
            None => s,
            Some(m) => m.meet(&s),
        });
    }
    merged.unwrap_or(entry)
}

fn walk_expr(t: &mut Tracker<'_>, expr: &HirExpr, state: &mut State) {
    match &expr.kind {
        HirExprKind::Local(id) => {
            check_readable(t, BindingKey::Local(id.0), expr.span, state);
        }
        HirExprKind::Param(id) => {
            check_readable(t, BindingKey::Param(id.0), expr.span, state);
        }
        HirExprKind::Call(c) => {
            // Walk args first so reads on the args (themselves Local/
            // Param) get checked against the entry state.
            for a in &c.args {
                walk_expr(t, a, state);
            }
            apply_call_consume(t, c, expr.span, state);
        }
        HirExprKind::Assign(a) => {
            walk_expr(t, &a.value, state);
            apply_lvalue_write(&a.target, state);
        }
        HirExprKind::Compound(c) => {
            walk_expr(t, &c.value, state);
            // Compound is a read-then-write of the same target — keep
            // it readable.
            apply_lvalue_write(&c.target, state);
        }
        HirExprKind::IncDec(d) => {
            apply_lvalue_write(&d.target, state);
        }
        HirExprKind::RefcountInc(inner) => {
            walk_expr(t, inner, state);
            if let Some(key) = key_of(inner) {
                *t.retain_counts.entry(key).or_insert(0) += 1;
            }
        }
        HirExprKind::RefcountDec(inner) => {
            walk_expr(t, inner, state);
            if let Some(key) = key_of(inner) {
                *t.release_counts.entry(key).or_insert(0) += 1;
            }
        }
        // Recurse through compound shapes by visiting their children.
        HirExprKind::Field(f) => walk_expr(t, &f.receiver, state),
        HirExprKind::SafeField(f) => walk_expr(t, &f.receiver, state),
        HirExprKind::Index(i) => {
            walk_expr(t, &i.receiver, state);
            walk_expr(t, &i.idx, state);
        }
        HirExprKind::ArithBinary(a) => {
            walk_expr(t, &a.lhs, state);
            walk_expr(t, &a.rhs, state);
        }
        HirExprKind::CmpBinary(c) => {
            walk_expr(t, &c.lhs, state);
            walk_expr(t, &c.rhs, state);
        }
        HirExprKind::LogicBinary(l) => {
            walk_expr(t, &l.lhs, state);
            walk_expr(t, &l.rhs, state);
        }
        HirExprKind::BitBinary(b) => {
            walk_expr(t, &b.lhs, state);
            walk_expr(t, &b.rhs, state);
        }
        HirExprKind::RangeBinary(r) => {
            walk_expr(t, &r.lo, state);
            walk_expr(t, &r.hi, state);
        }
        HirExprKind::Unary(u) => walk_expr(t, &u.operand, state),
        HirExprKind::Cast(c) => walk_expr(t, &c.expr, state),
        HirExprKind::TypeCheck(c) => walk_expr(t, &c.expr, state),
        HirExprKind::If(c) | HirExprKind::Ternary(c) => {
            walk_expr(t, &c.cond, state);
            // Branch-clone — same shape as the if-stmt above.
            let mut then_s = state.clone();
            walk_expr(t, &c.then_expr, &mut then_s);
            let mut else_s = state.clone();
            walk_expr(t, &c.else_expr, &mut else_s);
            *state = then_s.meet(&else_s);
        }
        // Other variants either don't reference bindings or wrap the
        // recursion through the visitor we don't run here.
        _ => {}
    }
}
