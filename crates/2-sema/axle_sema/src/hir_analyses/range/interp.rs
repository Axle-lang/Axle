//! Structured abstract interpreter — drives the environment through a
//! function body and, in `stamp` mode, elides provably-in-bounds index
//! checks.
//!
//! Straight-line code threads the environment left to right; an `if`
//! joins its branch environments at the merge; a loop runs its body to a
//! **fixpoint with 0-threshold widening** (so it terminates) and then
//! stamps the body once with the converged loop-head invariant — an
//! over-approximation of every iteration's state, which is what makes an
//! elision inside a loop sound. Cap exhaustion falls back to the ⊤
//! environment (every index stays `Checked`).
//!
//! `break` and `continue` hand their environment to the loop that owns their
//! target (`jumps`); a `catch` or `finally` starts from a state that covers
//! every point its `try` can leave from.
//!
//! A `for-of` over a `lo..hi` range seeds its induction variable to
//! `[lo, hi-1]` (or `[lo, hi]` when inclusive) — but only when the loop
//! body never writes that variable, since a body reassignment would
//! invalidate the loop-control range assumption (mirrors the demotion in
//! `index_signedness`).

use std::collections::HashSet;

use axle_hir::query::return_sites::tail_is_a_return;
use axle_hir::{
    CmpOp, HirBlock, HirElse, HirExpr, HirExprKind, HirForPattern, HirFunction, HirStmt,
    HirStmtKind, LocalId, LogicOp,
};

use axle_sema_kernel::dataflow::iterate_to_fixpoint;
use axle_sema_kernel::interval::{Interval, NEG_INF, POS_INF};

use crate::hir_analyses::range::env::{env_get, env_set, join_env, widen_env, Env};
use crate::hir_analyses::range::eval::eval;
use crate::hir_analyses::range::eval_pure::eval_pure;
use crate::hir_analyses::range::jumps::{exec_loop_body, record_jump, BodyExit, Jump};
use crate::hir_analyses::range::try_catch::exec_try_catch;
use crate::hir_analyses::range::RangeCtx;

/// Fixpoint round cap. Under the 0-threshold widening each tracked
/// endpoint moves at most a few times, so a real loop converges well
/// within this bound; exhausting it falls back to the ⊤ environment
/// (every index stays `Checked` — sound, just unoptimised).
const WIDEN_ROUND_LIMIT: u32 = 32;

/// Interpret a block, threading `env` through its statements and trailing
/// expression. Returns the exit environment.
///
/// A **nested** block's trailing expression is a block *value*; only a
/// function body's is a return, which is why the return recording lives in
/// [`exec_function_body`] and not here.
pub(crate) fn exec_block(ctx: &RangeCtx, block: &mut HirBlock, mut env: Env, stamp: bool) -> Env {
    for stmt in &mut block.stmts {
        env = exec_stmt(ctx, stmt, env, stamp);
    }
    if let Some(result) = &mut block.result {
        eval(ctx, &mut env, result, stamp);
    }
    env
}

/// Interpret a **function body**: [`exec_block`], except its trailing
/// expression is a *return value* and is recorded as one.
///
/// The two return carriers are enumerated by
/// [`axle_hir::query::return_sites`], and this is the second of them. Recording
/// only `HirStmtKind::Return` — the shape a statement walk finds — made the
/// summary producer join over a proper subset of the returns while believing it
/// had them all, which is a claim the tail path breaks rather than a bound it
/// merely misses.
pub(crate) fn exec_function_body(
    ctx: &RangeCtx,
    f: &mut HirFunction,
    mut env: Env,
    stamp: bool,
) -> Env {
    let tail_returns = tail_is_a_return(f);
    for stmt in &mut f.body.stmts {
        env = exec_stmt(ctx, stmt, env, stamp);
    }
    if let Some(result) = &mut f.body.result {
        let iv = eval(ctx, &mut env, result, stamp);
        if stamp && tail_returns {
            ctx.mark_return(result.id, iv);
        }
    }
    env
}

fn exec_stmt(ctx: &RangeCtx, stmt: &mut HirStmt, mut env: Env, stamp: bool) -> Env {
    match &mut stmt.kind {
        HirStmtKind::VariableDecl(d) => {
            let iv = match &mut d.init {
                Some(init) => eval(ctx, &mut env, init, stamp),
                None => Interval::top(),
            };
            env_set(&mut env, ctx, d.local, iv);
            env
        }
        HirStmtKind::Expression(e) => {
            eval(ctx, &mut env, e, stamp);
            env
        }
        HirStmtKind::Return(opt) => {
            if let Some(e) = opt {
                let iv = eval(ctx, &mut env, e, stamp);
                // The returned value is a *role* a consumer asks about, like a
                // division operand or an allocation count, and it reaches the
                // summary producer only if recorded here. Recorded **unfiltered**,
                // unlike the non-negativity marks: the producer narrows a premise
                // candidate against this interval, so a filtered one would leave it
                // nothing to work with.
                //
                // Unfiltered by *type* too, so the recorded set is exactly the set
                // `query::return_sites` enumerates. A type filter here would make
                // one listed node silently unrecorded, and the producer reads an
                // unrecorded node as "this path was never interpreted" — which is
                // the right reading for an unreachable return and the wrong one for
                // a return it simply declined to record.
                if stamp {
                    ctx.mark_return(e.id, iv);
                }
            }
            env
        }
        HirStmtKind::If(i) => {
            eval(ctx, &mut env, &mut i.condition, stamp);
            let then_env = exec_block(ctx, &mut i.then_block, env.clone(), stamp);
            let else_env = match &mut i.else_arm {
                Some(HirElse::Block(b)) => exec_block(ctx, b, env.clone(), stamp),
                Some(HirElse::ElseIf(s)) => exec_stmt(ctx, s, env.clone(), stamp),
                None => env.clone(),
            };
            join_env(&then_env, &else_env)
        }
        HirStmtKind::While(w) => run_loop(ctx, env, None, stamp, |c, e, s| {
            let mut e = e;
            eval(c, &mut e, &mut w.condition, s);
            // The body runs only when the guard holds, so refine the env by it
            // (`while (j < N)` ⇒ the body sees `j <= N-1`).
            narrow_true(c, &mut e, &w.condition);
            exec_loop_body(c, || exec_block(c, &mut w.body, e, s))
        }),
        HirStmtKind::DoWhile(dw) => run_loop(ctx, env, None, stamp, |c, e, s| {
            // A `continue` reaches the guard, so the guard reads the joined state.
            let body = exec_loop_body(c, || exec_block(c, &mut dw.body, e, s));
            let mut next_step = body.next_step;
            eval(c, &mut next_step, &mut dw.condition, s);
            BodyExit {
                next_step,
                broken: body.broken,
            }
        }),
        HirStmtKind::ForLoop(fl) => {
            // The init runs exactly once, before the loop.
            if let Some(init) = &mut fl.init {
                env = exec_stmt(ctx, init, env, stamp);
            }
            run_loop(ctx, env, None, stamp, |c, e, s| {
                let mut e = e;
                if let Some(cond) = &mut fl.condition {
                    eval(c, &mut e, cond, s);
                    narrow_true(c, &mut e, cond);
                }
                // A `continue` reaches the update, so the update reads the joined state.
                let body = exec_loop_body(c, || exec_block(c, &mut fl.body, e, s));
                let mut next_step = body.next_step;
                if let Some(u) = &mut fl.update {
                    eval(c, &mut next_step, u, s);
                }
                BodyExit {
                    next_step,
                    broken: body.broken,
                }
            })
        }
        HirStmtKind::ForOf(fo) => {
            eval(ctx, &mut env, &mut fo.iterable, stamp);
            let written = axle_hir::collect_binding_writes(&fo.body).0;
            let induction = induction_seed(ctx, &env, &fo.pattern, &fo.iterable, &written);
            run_loop(ctx, env, induction, stamp, |c, e, s| {
                exec_loop_body(c, || exec_block(c, &mut fo.body, e, s))
            })
        }
        HirStmtKind::Throw(t) => {
            eval(ctx, &mut env, &mut t.value, stamp);
            env
        }
        HirStmtKind::TryCatch(tc) => exec_try_catch(ctx, tc, env, stamp),
        HirStmtKind::TryResources(tr) => {
            for r in &mut tr.resources {
                eval(ctx, &mut env, &mut r.init, stamp);
            }
            exec_block(ctx, &mut tr.body, env, stamp)
        }
        HirStmtKind::Synchronized(s) => {
            if let Some(lock) = &mut s.lock {
                eval(ctx, &mut env, lock, stamp);
            }
            exec_block(ctx, &mut s.body, env, stamp)
        }
        HirStmtKind::SuperCall(sc) => {
            for a in &mut sc.args {
                eval(ctx, &mut env, a, stamp);
            }
            env
        }
        HirStmtKind::Block(b) => exec_block(ctx, b, env, stamp),
        HirStmtKind::Defer(inner) => {
            // A deferred statement runs at scope exit, reading whatever the
            // locals hold *then* — not at this textual point. The environment
            // captured here is stale (a local the deferred index depends on
            // may be reassigned after this statement and before scope exit),
            // so an index proven in-bounds against it could be out-of-bounds
            // at the real execution. Walk with `stamp = false` so nothing
            // inside the defer body is elided (its env effect is discarded
            // regardless); the safe direction is to keep every guard.
            let _ = exec_stmt(ctx, inner, env.clone(), false);
            env
        }
        // A reclaim reads the slot the store beside it writes: an index site,
        // compiler-inserted or not, so its index needs an interval like any
        // other.
        HirStmtKind::ReclaimSlot { place, .. } => {
            eval(ctx, &mut env, place, stamp);
            env
        }
        // The statement after a jump is not reached from it, so passing the env
        // on only widens what follows — sound; the target gets the state.
        HirStmtKind::Break => {
            record_jump(ctx, Jump::Break, &env);
            env
        }
        HirStmtKind::Continue => {
            record_jump(ctx, Jump::Continue, &env);
            env
        }
        // Compiler-inserted releases carry no index site of their own and
        // write no tracked scalar local — pass the env through unchanged.
        HirStmtKind::Free(_)
        | HirStmtKind::FreeArray { .. }
        | HirStmtKind::StringFree(_)
        | HirStmtKind::MutexDestroy(_)
        | HirStmtKind::CloseStdlibHandle { .. }
        | HirStmtKind::StackDtor { .. }
        | HirStmtKind::DropOwnedObject { .. }
        | HirStmtKind::DropEnumPayload { .. }
        | HirStmtKind::DropArray { .. }
        | HirStmtKind::DropClosureEnv { .. }
        | HirStmtKind::ArrayFill(_)
        | HirStmtKind::ArrayCopy(_)
        | HirStmtKind::ArrayMove(_)
        | HirStmtKind::NestedItem(_)
        | HirStmtKind::Error => env,
    }
}

/// Solve a loop to a fixpoint over the environment, then stamp its body
/// once with the converged loop-head invariant and return the post-loop
/// environment.
///
/// `induction` seeds a `for-of` counter to its range each round (the loop
/// control owns it). `transfer` runs one iteration's env effect — what
/// reaches the next iteration, and what `break` carries out; it is
/// called dry (`stamp = false`) during the fixpoint and once with the
/// caller's `stamp` for the final pass. On cap exhaustion the stamping
/// head is ⊤ (empty env) — sound, no elision.
///
/// The round-to-round step folds through
/// [`axle_sema_kernel::dataflow::iterate_to_fixpoint`]: the kernel owns the
/// `next == prev` convergence test and the [`WIDEN_ROUND_LIMIT`] hard cap,
/// while this function supplies the step (a dry `transfer` + `join` + the
/// range-specific [`widen_env`]) as its lattice policy.
fn run_loop<F>(
    ctx: &RangeCtx,
    entry: Env,
    induction: Option<(LocalId, Interval)>,
    stamp: bool,
    mut transfer: F,
) -> Env
where
    F: FnMut(&RangeCtx, Env, bool) -> BodyExit,
{
    let mut head = entry.clone();
    if let Some((v, iv)) = induction {
        env_set(&mut head, ctx, v, iv);
    }
    let thresholds = ctx.widen_thresholds();
    let fx = iterate_to_fixpoint(head, WIDEN_ROUND_LIMIT, |head| {
        let body_exit = transfer(ctx, head.clone(), false).next_step;
        let mut cand = join_env(head, &body_exit);
        if let Some((v, iv)) = induction {
            env_set(&mut cand, ctx, v, iv);
        }
        widen_env(head, &cand, thresholds)
    });
    let mut stamp_head = if fx.converged { fx.state } else { Env::new() };
    if let Some((v, iv)) = induction {
        env_set(&mut stamp_head, ctx, v, iv);
    }
    let exit = transfer(ctx, stamp_head, stamp);
    // Post-loop: the zero-iteration path (entry) joined with the body
    // exit and every `break`; the induction variable leaves scope, so it is
    // unconstrained back to ⊤ (which `MapLattice::set` drops from the map).
    let mut post = join_env(&entry, &exit.next_step);
    if let Some(broken) = &exit.broken {
        post = join_env(&post, broken);
    }
    if let Some((v, _)) = induction {
        post.set(v, Interval::top());
    }
    post
}

/// Refine `env` under the assumption that `cond` is true — the loop-guard
/// filter that lets a `while (j < N)` body see `j <= N-1`. Only the simple
/// `Local <cmp> expr` (and its mirror) and `&&` shapes tighten a range;
/// every other condition leaves `env` unchanged (sound: a missed refinement
/// only keeps a wider, still-valid range). Applied where the guard provably
/// dominates the body (a `while` / `for` head), never a `do-while` tail.
fn narrow_true(ctx: &RangeCtx, env: &mut Env, cond: &HirExpr) {
    match &cond.kind {
        HirExprKind::LogicBinary(l) if matches!(l.op, LogicOp::And) => {
            // Both conjuncts hold on the taken edge.
            narrow_true(ctx, env, &l.lhs);
            narrow_true(ctx, env, &l.rhs);
        }
        HirExprKind::CmpBinary(c) => {
            if let HirExprKind::Local(v) = &c.lhs.kind {
                let bound = eval_pure(ctx, env, &c.rhs);
                narrow_local(env, ctx, *v, c.op, bound);
            } else if let HirExprKind::Local(v) = &c.rhs.kind {
                let bound = eval_pure(ctx, env, &c.lhs);
                narrow_local(env, ctx, *v, flip_cmp(c.op), bound);
            }
        }
        _ => {}
    }
}

/// Intersect `env[v]` with the constraint `v <op> bound`. A comparison
/// against a range `bound = [blo, bhi]` yields the soundest one-sided bound
/// (`v < bound` ⇒ `v <= bhi-1`, `v > bound` ⇒ `v >= blo+1`, …).
fn narrow_local(env: &mut Env, ctx: &RangeCtx, v: LocalId, op: CmpOp, bound: Interval) {
    let Interval::Range { lo: blo, hi: bhi } = bound else {
        return;
    };
    let constraint = match op {
        CmpOp::Less => Interval::range(NEG_INF, dec(bhi)),
        CmpOp::LessEq => Interval::range(NEG_INF, bhi),
        CmpOp::Greater => Interval::range(inc(blo), POS_INF),
        CmpOp::GreaterEq => Interval::range(blo, POS_INF),
        CmpOp::Eq => bound,
        // `!=` cannot tighten a contiguous interval.
        CmpOp::NotEq => return,
    };
    let refined = env_get(env, ctx, v).meet(constraint);
    env_set(env, ctx, v, refined);
}

/// Flip a comparison when the tracked local is the right operand
/// (`N > j` ⇒ `j < N`).
fn flip_cmp(op: CmpOp) -> CmpOp {
    match op {
        CmpOp::Less => CmpOp::Greater,
        CmpOp::LessEq => CmpOp::GreaterEq,
        CmpOp::Greater => CmpOp::Less,
        CmpOp::GreaterEq => CmpOp::LessEq,
        CmpOp::Eq => CmpOp::Eq,
        CmpOp::NotEq => CmpOp::NotEq,
    }
}

/// Saturating `±1` that leaves the ∓∞ sentinels fixed.
fn dec(x: i128) -> i128 {
    if x == NEG_INF || x == POS_INF {
        x
    } else {
        x.saturating_sub(1)
    }
}

fn inc(x: i128) -> i128 {
    if x == NEG_INF || x == POS_INF {
        x
    } else {
        x.saturating_add(1)
    }
}

/// The `[lo, hi-1]` (exclusive) / `[lo, hi]` (inclusive) interval a
/// `for v of lo..hi` binds to `v`, or `None` when the iterable is not a
/// literal-shaped range, the bounds are unknown, or the loop body writes
/// `v` (which would break the loop-control range assumption).
fn induction_seed(
    ctx: &RangeCtx,
    env: &Env,
    pattern: &HirForPattern,
    iterable: &HirExpr,
    written: &HashSet<LocalId>,
) -> Option<(LocalId, Interval)> {
    let HirForPattern::Identifier(v) = pattern else {
        return None;
    };
    if written.contains(v) {
        return None;
    }
    let HirExprKind::RangeBinary(r) = &iterable.kind else {
        return None;
    };
    let lo = eval_pure(ctx, env, &r.lo);
    let hi = eval_pure(ctx, env, &r.hi);
    let upper = if r.inclusive {
        hi
    } else {
        hi.sub(Interval::constant(1))
    };
    match (lo, upper) {
        (Interval::Range { lo: a, .. }, Interval::Range { hi: b, .. }) => {
            Some((*v, Interval::range(a, b)))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::collections::HashMap;

    use axle_diagnostics::Span;
    use axle_hir::{HirNodeId, HirRangeBinary, HirType, RangeSignedness};

    use super::*;

    fn ctx() -> RangeCtx {
        RangeCtx::for_test(Default::default())
    }

    /// A `RangeCtx` carrying an explicit widening threshold ladder — the
    /// input `run_loop`'s kernel-fixpoint step reads via
    /// `ctx.widen_thresholds()`. Neither `RangeCtx::for_test` constructor
    /// exposes this, and the field is private to the `range` module, which
    /// `interp` is a descendant of.
    fn ctx_with_thresholds(widen_thresholds: Vec<i128>) -> RangeCtx {
        RangeCtx {
            poisoned: HashSet::new(),
            local_ranges: HashMap::new(),
            widen_thresholds,
            param_ranges: HashMap::new(),
            nonneg: RefCell::new(HashMap::new()),
            ret_ranges: RefCell::new(HashMap::new()),
            fn_returns: HashMap::new(),
            jump_frames: RefCell::new(Vec::new()),
        }
    }

    fn int_lit(n: i128) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I64,
            HirExprKind::IntLiteral(n),
        )
    }

    fn range(lo: HirExpr, hi: HirExpr, inclusive: bool) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Range(Box::new(HirType::I64)),
            HirExprKind::RangeBinary(HirRangeBinary {
                inclusive,
                lo: Box::new(lo),
                hi: Box::new(hi),
                signedness: RangeSignedness::MixedSigned,
            }),
        )
    }

    #[test]
    fn test_induction_seed_exclusive_range_binds_lo_to_hi_minus_one() {
        // `for i of 0..8` binds i ∈ [0, 7].
        let ctx = ctx();
        let env = Env::new();
        let written = HashSet::new();
        let iterable = range(int_lit(0), int_lit(8), false);
        let seed = induction_seed(
            &ctx,
            &env,
            &HirForPattern::Identifier(LocalId::new(0)),
            &iterable,
            &written,
        );
        assert_eq!(seed, Some((LocalId::new(0), Interval::range(0, 7))));
    }

    #[test]
    fn test_induction_seed_written_var_is_not_seeded() {
        // A body reassignment of the induction var forbids the range seed.
        let ctx = ctx();
        let env = Env::new();
        let mut written = HashSet::new();
        written.insert(LocalId::new(0));
        let iterable = range(int_lit(0), int_lit(8), false);
        let seed = induction_seed(
            &ctx,
            &env,
            &HirForPattern::Identifier(LocalId::new(0)),
            &iterable,
            &written,
        );
        assert_eq!(seed, None);
    }

    #[test]
    fn test_run_loop_lcg_style_transfer_converges_and_proves_nonneg() {
        // `seed = (seed * 1103515245) % 2147483647`, entered at 12345 — the
        // same LCG shape `mod.rs`'s end-to-end
        // `test_run_lcg_modulo_index_proves_nonneg_and_elides` exercises
        // through the full `HirStmtKind::While` path, pinned here directly
        // at the `run_loop` kernel fixpoint: the modulus threshold in the
        // ladder is what keeps the widened bound at `M-1` instead of losing
        // it to `+inf` (mirrors `collect_widen_thresholds`).
        let ctx = ctx_with_thresholds(vec![2147483646]);
        let mut entry = Env::new();
        env_set(&mut entry, &ctx, LocalId::new(0), Interval::constant(12345));
        let result = run_loop(&ctx, entry, None, true, |c, e, _stamp| {
            let mut e = e;
            let seed = env_get(&e, c, LocalId::new(0));
            let next = seed
                .mul(Interval::constant(1103515245))
                .rem_const(2147483647);
            env_set(&mut e, c, LocalId::new(0), next);
            BodyExit {
                next_step: e,
                broken: None,
            }
        });
        let proven = env_get(&result, &ctx, LocalId::new(0));
        assert!(proven.is_nonneg(), "the LCG seed must stay provably >= 0");
        assert_eq!(proven, Interval::range(0, 2147483646));
    }

    #[test]
    fn test_run_loop_ungrounded_growth_exhausts_cap_and_falls_back_to_top() {
        // A transfer that grows the tracked bound by exactly 1 each round,
        // fed a threshold ladder dense enough to snap to that exact value
        // every round (never jumping to +inf early) — the shape that
        // exhausts `WIDEN_ROUND_LIMIT` without two consecutive rounds ever
        // agreeing. On cap exhaustion the stamping head collapses to the
        // all-⊤ environment (`Env::new()`) before the final transfer runs,
        // so the local's bound is lost rather than stamped stale.
        let ctx = ctx_with_thresholds((1..=64).collect());
        let mut entry = Env::new();
        env_set(&mut entry, &ctx, LocalId::new(0), Interval::constant(0));
        let result = run_loop(&ctx, entry, None, true, |c, e, _stamp| {
            let mut e = e;
            let cur = env_get(&e, c, LocalId::new(0));
            let next = match cur {
                Interval::Range { hi, .. } if hi != NEG_INF && hi != POS_INF => {
                    Interval::range(0, hi + 1)
                }
                _ => Interval::top(),
            };
            env_set(&mut e, c, LocalId::new(0), next);
            BodyExit {
                next_step: e,
                broken: None,
            }
        });
        assert_eq!(env_get(&result, &ctx, LocalId::new(0)), Interval::top());
    }
}
