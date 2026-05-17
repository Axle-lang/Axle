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

/// Walk a loop body to fixpoint.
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
    // Body-introduced `let` bindings are scope-local to one
    // iteration: a `let b = make_box(); consume(b);` shape rebinds
    // `b` to a fresh value at the start of every turn, so the
    // analyser must not let iter N's `b: Consumed` (or
    // `MaybeConsumed`) leak into iter N+1's entry state via the
    // fixpoint meet. Collect once before iterating; forget after
    // each `walk_block` and before the meet.
    let mut body_locals: Vec<u32> = Vec::new();
    collect_body_locals(body, &mut body_locals);

    let mut iterations = 0;
    let mut converged = false;
    for _ in 0..MAX_LOOP_ITERS {
        iterations += 1;
        let prev = state.clone();
        walk_block(t, body, state);
        // Drop body-local entries before the meet so a fresh
        // iteration's rebind starts from a clean slot rather than
        // widening with the previous iteration's terminal state.
        state.forget_local_keys(&body_locals);
        // Branch-join the post-body state with the entry state, so
        // bindings that disagree across iterations widen to
        // `MaybeConsumed` (or `Dropped` / etc., per `meet`).
        *state = state.meet(&prev);
        if *state == prev {
            converged = true;
            break;
        }
    }
    // If we hit the cap without converging, the lattice silently
    // widens to the last computed state — still sound, but might
    // miss a diagnostic the next iteration would have surfaced.
    // Surface the cap hit in debug builds so a regression that
    // explodes lattice depth is visible during development. Release
    // stays silent because soundness isn't affected and the cap
    // hit is benign for realistic programs (lattice has 6 reachable
    // states per binding) — but the
    // `AXLE_DEBUG_OWNERSHIP_FIXPOINT=1` env var opts in to a
    // release-time stderr log so a user investigating ownership
    // diagnostics on their own code can confirm whether the cap
    // ever fires.
    if !converged && iterations == MAX_LOOP_ITERS {
        debug_assert!(
            converged,
            "ownership flow lattice did not converge within {} iterations \
             on a loop body at {:?} — widened state may miss a diagnostic; \
             investigate if this fires on user code",
            MAX_LOOP_ITERS, body.span
        );
        if std::env::var_os("AXLE_DEBUG_OWNERSHIP_FIXPOINT").is_some() {
            eprintln!(
                "axle: ownership flow lattice widened after {} iterations \
                 on a loop body at {:?}; some E05xx diagnostics may be missed",
                MAX_LOOP_ITERS, body.span
            );
        }
    }
    dedupe_errors_from(t.errors, errors_before);
}

/// Recursively gather every `LocalId` introduced by a
/// `VariableDecl` reachable from `block` — through nested control
/// flow (`if`/`while`/`for`/`switch`) **and** through expression
/// positions that can contain blocks (a `let`-rhs whose initialiser
/// is a `Block` expression, a `match` arm body, …). Used by
/// `walk_loop_body_fixpoint` to know which bindings to forget
/// between iterations so the lattice doesn't smear a body-local's
/// terminal state into the next turn's entry.
///
/// Implementation rides `HirVisit` so every nested `HirStmt` /
/// `HirExpr` reachable from the body is visited automatically —
/// adding a new HIR variant that can carry a `VariableDecl`
/// inherits coverage without touching this collector.
fn collect_body_locals(block: &HirBlock, out: &mut Vec<u32>) {
    use axle_hir::visitor::{walk_hir_block, walk_hir_stmt, HirVisit};

    struct Collector<'a> {
        out: &'a mut Vec<u32>,
    }

    impl<'a> HirVisit for Collector<'a> {
        fn visit_stmt(&mut self, stmt: &HirStmt) {
            if let HirStmtKind::VariableDecl(v) = &stmt.kind {
                self.out.push(v.local.0);
            }
            walk_hir_stmt(self, stmt);
        }
    }

    let mut c = Collector { out };
    walk_hir_block(&mut c, block);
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
        // Idiom-rewritten loops walk their constituent expressions
        // exactly the way the original `for-of` arms do — there's no
        // induction binding to observe, only the receivers / range /
        // value sub-expressions.
        HirStmtKind::ArrayFill(af) => {
            walk_expr(t, &af.dst, state);
            walk_expr(t, &af.range.lo, state);
            walk_expr(t, &af.range.hi, state);
            walk_expr(t, &af.value, state);
        }
        HirStmtKind::ArrayCopy(ac) => {
            walk_expr(t, &ac.dst, state);
            walk_expr(t, &ac.src, state);
            walk_expr(t, &ac.range.lo, state);
            walk_expr(t, &ac.range.hi, state);
        }

        // ── Exception / concurrency / cleanup flow ────────────────
        // Each arm below was previously a no-op; the tracker now
        // descends into operand / body so that consume diagnostics
        // surface on these paths too. The state-flow semantics are
        // best-effort:
        //   - Throw: walks operand; reads after the throw stay in
        //     the same state (a meaningful "post-throw unreachable"
        //     model would need a richer lattice).
        //   - TryCatch: walks try-block + every catch arm from the
        //     entry state and meets the post-arm states, the same
        //     branch-merge shape used for Switch / If.
        //   - TryResources: walks the resource init exprs, then the
        //     body, sequentially (resources stay live for the body).
        //   - Synchronized: walks the lock expression and the body.
        //   - SuperCall: walks every argument.
        //   - Defer: existing pre-fix descend into the deferred stmt.
        HirStmtKind::Break | HirStmtKind::Continue => {} // no binding observed
        HirStmtKind::Throw(e) => walk_expr(t, e, state),
        HirStmtKind::TryCatch(tc) => {
            let entry = state.clone();
            let mut try_state = entry.clone();
            walk_block(t, &tc.try_block, &mut try_state);
            let mut merged: State = try_state;
            for c in &tc.catches {
                let mut catch_state = entry.clone();
                walk_block(t, &c.body, &mut catch_state);
                merged = merged.meet(&catch_state);
            }
            *state = merged;
        }
        HirStmtKind::TryResources(tr) => {
            for r in &tr.resources {
                walk_expr(t, &r.init, state);
            }
            walk_block(t, &tr.body, state);
        }
        HirStmtKind::Synchronized(s) => {
            if let Some(lock) = &s.lock {
                walk_expr(t, lock, state);
            }
            walk_block(t, &s.body, state);
        }
        HirStmtKind::SuperCall(sc) => {
            for a in &sc.args {
                walk_expr(t, a, state);
            }
        }
        HirStmtKind::Defer(inner) => walk_stmt(t, inner, state),
        HirStmtKind::Unset(_) => {} // local scope removal — out of scope
        HirStmtKind::NestedItem(_) => {} // hoisted to top-level by sema
        HirStmtKind::Error => {}    // sema diagnostic already emitted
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
        HirExprKind::TupleAccess { base, .. } => walk_expr(t, base, state),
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

        // ── Recurse-only variants ─────────────────────────────────
        // No binding state changes here, but each carries
        // `HirExpr` children whose reads the tracker must observe
        // (use-after-free / use-after-consume) so it issues
        // E0506 / E0508 in aggregate / pointer / branch / async /
        // match positions. Pure leaves remain `=> {}`. Adding a
        // new variant below must be a deliberate decision: leaf
        // or recurse — never silent fall-through.
        HirExprKind::StringConcat { parts } => {
            for p in parts {
                walk_expr(t, p, state);
            }
        }
        HirExprKind::StackAlloc(a) | HirExprKind::HeapAlloc(a) | HirExprKind::SharedAlloc(a) => {
            for arg in &a.args {
                walk_expr(t, arg, state);
            }
        }
        HirExprKind::ArenaAlloc(a) => {
            for arg in &a.args {
                walk_expr(t, arg, state);
            }
        }
        HirExprKind::MallocArray(m) => walk_expr(t, &m.count, state),
        HirExprKind::StructInit(s) => {
            for f in &s.fields {
                walk_expr(t, &f.value, state);
            }
        }
        HirExprKind::ArrayInit(xs) | HirExprKind::TupleInit(xs) => {
            for x in xs {
                walk_expr(t, x, state);
            }
        }
        HirExprKind::ArrayRepeat { value, .. } => walk_expr(t, value, state),
        HirExprKind::Block(b) => walk_block(t, b, state),
        HirExprKind::Match(m) => {
            walk_expr(t, &m.scrutinee, state);
            // Branch-clone per arm and meet the post-states so a
            // consume in one arm is widened to MaybeConsumed
            // across the merge — same shape as If / Ternary.
            let mut merged: Option<State> = None;
            for arm in &m.arms {
                let mut arm_state = state.clone();
                if let Some(g) = &arm.guard {
                    walk_expr(t, g, &mut arm_state);
                }
                walk_expr(t, &arm.body, &mut arm_state);
                merged = Some(match merged {
                    None => arm_state,
                    Some(prev) => prev.meet(&arm_state),
                });
            }
            if let Some(out) = merged {
                *state = out;
            }
        }
        HirExprKind::Deref(inner) | HirExprKind::AddrOf(inner) => walk_expr(t, inner, state),
        HirExprKind::Spawn(inner) => walk_expr(t, inner, state),
        HirExprKind::AsyncBlock(b) => walk_block(t, b, state),
        HirExprKind::Await(a) => {
            walk_expr(t, &a.future, state);
            if let Some(timeout) = &a.timeout {
                walk_expr(t, timeout, state);
            }
        }

        // ── Pure leaves ────────────────────────────────────────────
        HirExprKind::IntLiteral(_)
        | HirExprKind::FloatLiteral(_)
        | HirExprKind::BoolLiteral(_)
        | HirExprKind::CharLiteral(_)
        | HirExprKind::StringLiteral(_)
        | HirExprKind::NullLiteral => {}
        HirExprKind::Global(_) | HirExprKind::This | HirExprKind::ScopedPath { .. } => {}
        HirExprKind::Lambda(_) => {} // captures live on HirProgram.lambdas, walked separately
        HirExprKind::NullCoalesce(nc) => {
            // Both sides are read in the source order: `lhs` once
            // unconditionally, `rhs` only on the null path. The
            // ownership tracker treats this as a sequential read of
            // both subexpressions — the runtime branch doesn't
            // change which bindings could have been consumed.
            walk_expr(t, &nc.lhs, state);
            walk_expr(t, &nc.rhs, state);
        }
        HirExprKind::Error => {} // sema diagnostic already emitted
    }
}
