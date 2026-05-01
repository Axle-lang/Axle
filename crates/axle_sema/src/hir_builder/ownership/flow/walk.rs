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

/// Statement-level walker.
///
/// Match is **exhaustive by construction** — adding a new
/// `HirStmtKind` variant must trigger a compile error here so the
/// invariant doc'd in `04-SEMA.md` §8.1 ("every HIR walker rides
/// `HirVisit`; no hand-rolled match cascades") stays load-bearing.
/// The minimal-tracker policy is **read-only on bindings**: any
/// statement variant that doesn't write a `BindingState` keeps the
/// shape `=> {}` with a justification grouped at the bottom. If a
/// new variant introduces ownership-relevant edges (e.g. a hypothetical
/// `Bind(name = expr)`), it must be wired here, not silently fall through.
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

        // ── Out-of-scope statement variants ───────────────────────
        // Each arm below is intentionally a no-op for the minimal
        // tracker. They either don't reference bindings, are exception
        // flow that the tracker doesn't model, or are concurrency /
        // synchronisation primitives whose interaction with ownership
        // is handled by separate passes. Keeping them as explicit arms
        // (rather than `_ => {}`) ensures that any **new** stmt variant
        // breaks the build until a maintainer makes a deliberate
        // decision about its ownership semantics.
        HirStmtKind::Break | HirStmtKind::Continue => {} // no binding observed
        HirStmtKind::Throw(_) | HirStmtKind::TryCatch(_) | HirStmtKind::TryResources(_) => {} // exception flow — out of scope
        HirStmtKind::Synchronized(_) => {} // lock-guarded body — out of scope
        HirStmtKind::Defer(_) => {}        // deferred LIFO — out of scope
        HirStmtKind::SuperCall(_) => {}    // ctor delegation — out of scope
        HirStmtKind::Unset(_) => {}        // local scope removal — out of scope
        HirStmtKind::NestedItem(_) => {}   // hoisted to top-level by sema
        HirStmtKind::Error => {}           // sema diagnostic already emitted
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

        // ── Out-of-scope expression variants ──────────────────────
        // Same exhaustivity rule as `walk_stmt`: every remaining
        // `HirExprKind` variant is listed explicitly so a new one
        // can't slip past the tracker silently. Each arm below is a
        // **no-op on `state`** by design — either the variant is a
        // pure leaf (literal, This, ScopedPath, Global, Error,
        // Lambda) with no binding read, or it wraps a recursion the
        // minimal tracker intentionally skips (allocation args,
        // struct/array/tuple element exprs, deref/addr-of, async /
        // spawn / await, match arms). The escape collector,
        // `consume::check`, and `mutate::check` re-walk these
        // shapes for the dimensions they care about; the flow
        // tracker's job is the LiveOwned/Consumed/Dropped lattice
        // only. Adding a new variant here is a deliberate choice:
        // either it really is a binding-irrelevant leaf (`=> {}`)
        // or it carries an `HirExpr` whose ownership reads the
        // tracker must observe — in which case wire `walk_expr`
        // recursion explicitly above.
        HirExprKind::IntLiteral(_)
        | HirExprKind::FloatLiteral(_)
        | HirExprKind::BoolLiteral(_)
        | HirExprKind::CharLiteral(_)
        | HirExprKind::StringLiteral(_)
        | HirExprKind::NullLiteral => {} // pure leaves
        HirExprKind::Global(_) | HirExprKind::This | HirExprKind::ScopedPath { .. } => {} // non-binding refs
        HirExprKind::StringConcat { .. } => {} // out of scope — string lowering
        HirExprKind::StackAlloc(_)
        | HirExprKind::HeapAlloc(_)
        | HirExprKind::ArenaAlloc(_)
        | HirExprKind::SharedAlloc(_)
        | HirExprKind::MallocArray(_) => {} // alloc args walked by escape, not flow
        HirExprKind::StructInit(_)
        | HirExprKind::ArrayInit(_)
        | HirExprKind::ArrayRepeat { .. }
        | HirExprKind::TupleInit(_) => {} // aggregate elements walked by escape, not flow
        HirExprKind::Block(_) => {}            // expr-block — out of scope (sema rarely emits this)
        HirExprKind::Match(_) => {}            // out of scope — pattern flow not modelled
        HirExprKind::Deref(_) | HirExprKind::AddrOf(_) => {} // pointer ops — out of scope
        HirExprKind::Spawn(_) | HirExprKind::AsyncBlock(_) | HirExprKind::Await(_) => {} // concurrency
        HirExprKind::Lambda(_) => {} // captures live on HirProgram.lambdas, walked separately
        HirExprKind::Error => {}     // sema diagnostic already emitted
    }
}
