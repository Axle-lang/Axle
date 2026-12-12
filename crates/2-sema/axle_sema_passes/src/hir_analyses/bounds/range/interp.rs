//! Structured abstract interpreter — drives the environment through a
//! function body and, in `RangeMode::Stamp`, elides provably-in-bounds index
//! checks.
//!
//! Straight-line code threads the environment left to right; an `if` starts
//! each branch from the environment its condition allows ([`super::narrow`]) and
//! joins at the merge the environments of the branches that fall through (an arm
//! that returns, throws or jumps does not reach it); a loop runs its body to a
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
//! `index_signedness`). A counter that body steps once per iteration is held to
//! `[c0, c0 + step * trips]` there too, which the widening alone would lose.

use std::collections::HashSet;

use axle_hir_core::ids::LocalId;
use axle_interval::Interval;

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::HirFunction;
use axle_hir::query::return_sites::tail_is_a_return;
use axle_hir::stmt::{
    HirBlock, HirDoWhileStmt, HirElse, HirForLoopStmt, HirForOfStmt, HirForPattern, HirStmt,
    HirStmtKind, HirWhileStmt,
};

use axle_sema_kernel::dataflow::iterate_to_fixpoint;

use crate::hir_analyses::range::counter::{
    counter_pins, stamp_trip_ceiling, trip_ceiling, CounterPin,
};
use crate::hir_analyses::range::env::{env_set, join_env, widen_env, Env};
use crate::hir_analyses::range::eval::eval;
use crate::hir_analyses::range::eval_pure::eval_pure;
use crate::hir_analyses::range::jumps::{exec_loop_body, record_jump, BodyExit, Jump};
use crate::hir_analyses::range::loop_guard;
use crate::hir_analyses::range::narrow::{condition_is_write_free, narrow_false, narrow_true};
use crate::hir_analyses::range::try_catch::exec_try_catch;
use crate::hir_analyses::range::{RangeCtx, RangeMode};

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
pub(crate) fn exec_block(ctx: &RangeCtx, block: &mut HirBlock, env: Env, mode: RangeMode) -> Env {
    let mut env = exec_stmts(ctx, &mut block.stmts, env, mode);
    if let Some(result) = &mut block.result {
        eval(ctx, &mut env, result, mode);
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
    env: Env,
    mode: RangeMode,
) -> Env {
    let tail_returns = tail_is_a_return(f);
    let mut env = exec_stmts(ctx, &mut f.body.stmts, env, mode);
    if let Some(result) = &mut f.body.result {
        let iv = eval(ctx, &mut env, result, mode);
        if mode.stamps() && tail_returns {
            ctx.mark_return(result.id, iv);
        }
    }
    env
}

/// Thread `env` through `stmts` left to right.
fn exec_stmts(ctx: &RangeCtx, stmts: &mut [HirStmt], env: Env, mode: RangeMode) -> Env {
    stmts
        .iter_mut()
        .fold(env, |env, stmt| exec_stmt(ctx, stmt, env, mode))
}

fn exec_stmt(ctx: &RangeCtx, stmt: &mut HirStmt, mut env: Env, mode: RangeMode) -> Env {
    match &mut stmt.kind {
        HirStmtKind::VariableDecl(d) => {
            let iv = match &mut d.init {
                Some(init) => eval(ctx, &mut env, init, mode),
                None => Interval::top(),
            };
            env_set(&mut env, ctx, d.local, iv);
            if let Some(init) = &d.init {
                ctx.bind_held_range(&mut env, d.local, init);
            }
            env
        }
        HirStmtKind::Expression(e) => {
            eval(ctx, &mut env, e, mode);
            env
        }
        HirStmtKind::Return(opt) => {
            if let Some(e) = opt {
                let iv = eval(ctx, &mut env, e, mode);

                // The returned value is a *role* a consumer asks about, and it
                // reaches the summary producer only if recorded here. Recorded
                // **unfiltered** by type so the set is exactly `query::return_sites`'s:
                // a filtered-out node would read downstream as "never interpreted".
                if mode.stamps() {
                    ctx.mark_return(e.id, iv);
                }
            }
            env
        }
        HirStmtKind::If(i) => {
            eval(ctx, &mut env, &mut i.condition, mode);
            let (mut on_true, mut on_false) = (env.clone(), env);
            if condition_is_write_free(&i.condition) {
                narrow_true(ctx, &mut on_true, &i.condition);
                narrow_false(ctx, &mut on_false, &i.condition);
            }
            let then_leaves = i.then_block.leaves_join();
            let else_leaves = match &i.else_arm {
                Some(HirElse::Block(b)) => b.leaves_join(),
                Some(HirElse::ElseIf(s)) => s.leaves_join(),
                None => false,
            };
            let then_env = exec_block(ctx, &mut i.then_block, on_true, mode);
            let else_env = match &mut i.else_arm {
                Some(HirElse::Block(b)) => exec_block(ctx, b, on_false, mode),
                Some(HirElse::ElseIf(s)) => exec_stmt(ctx, s, on_false, mode),
                None => on_false,
            };
            merge_branches(then_env, then_leaves, else_env, else_leaves)
        }
        HirStmtKind::While(w) => exec_while(ctx, w, env, mode),
        HirStmtKind::DoWhile(dw) => exec_do_while(ctx, dw, env, mode),
        HirStmtKind::ForLoop(fl) => exec_for_loop(ctx, fl, env, mode),
        HirStmtKind::ForOf(fo) => exec_for_of(ctx, fo, env, mode),
        HirStmtKind::Throw(t) => {
            eval(ctx, &mut env, &mut t.value, mode);
            env
        }
        HirStmtKind::TryCatch(tc) => exec_try_catch(ctx, tc, env, mode),
        HirStmtKind::Synchronized(s) => {
            eval(ctx, &mut env, &mut s.lock, mode);
            exec_block(ctx, &mut s.body, env, mode)
        }
        HirStmtKind::SuperCall(sc) => {
            for a in &mut sc.args {
                eval(ctx, &mut env, a, mode);
            }
            env
        }
        HirStmtKind::Block(b) => exec_block(ctx, b, env, mode),
        HirStmtKind::Defer(inner) => {
            // A deferred statement runs at scope exit, reading whatever the locals
            // hold *then*, so the environment captured here is stale — an index
            // proven in-bounds against it could be out-of-bounds at the real
            // execution. Walk with `RangeMode::Measure` so nothing inside is elided.
            let _ = exec_stmt(ctx, inner, env.clone(), RangeMode::Measure);
            env
        }

        // A reclaim reads the slot the store beside it writes: an index site,
        // compiler-inserted or not, so its index needs an interval like any
        // other.
        HirStmtKind::ReclaimSlot { place, .. } => {
            eval(ctx, &mut env, place, mode);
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
        | HirStmtKind::CancelFutureHandle { .. }
        | HirStmtKind::StackDtor { .. }
        | HirStmtKind::DropOwnedObject { .. }
        | HirStmtKind::DropTraitObject { .. }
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

/// The state after an `if`: the join of the two arms, minus an arm that leaves
/// the statement by a `return`, a `throw`, a `break` or a `continue` — what
/// follows the `if` is reached only through the other arm, which is how
/// `if (x < 0 || x >= 28) { return 0; }` proves `x` inside `[0, 27]` after it.
///
/// A jump hands its own state to its target when it executes
/// ([`record_jump`]), so dropping the arm here loses nothing a loop needs. When
/// both arms leave, nothing follows, and the join is the harmless answer.
fn merge_branches(then_env: Env, then_leaves: bool, else_env: Env, else_leaves: bool) -> Env {
    match (then_leaves, else_leaves) {
        (true, false) => else_env,
        (false, true) => then_env,
        (true, true) | (false, false) => join_env(&then_env, &else_env),
    }
}

/// `while (cond) { body }`: the guard is tested before every iteration, and the
/// intervals of its operands are filed for `short_trip` on the stamping round.
fn exec_while(ctx: &RangeCtx, w: &mut HirWhileStmt, env: Env, mode: RangeMode) -> Env {
    let first_test = loop_guard::entry_operands(ctx, &env, &mut w.condition, mode);
    run_loop(ctx, env, LoopSeeds::none(), mode, |c, e, s| {
        let mut e = e;
        loop_guard::file(c, first_test, &e, &mut w.condition, s);
        eval(c, &mut e, &mut w.condition, s);
        // The body runs only when the guard holds, so refine the env by it
        // (`while (j < N)` ⇒ the body sees `j <= N-1`) — unless the guard
        // writes, in which case a bound read after its own write was not the
        // bound compared against.
        if condition_is_write_free(&w.condition) {
            narrow_true(c, &mut e, &w.condition);
        }
        exec_loop_body(c, || exec_block(c, &mut w.body, e, s))
    })
}

/// `do { body } while (cond)`: the guard is tested after the body.
fn exec_do_while(ctx: &RangeCtx, dw: &mut HirDoWhileStmt, env: Env, mode: RangeMode) -> Env {
    run_loop(ctx, env, LoopSeeds::none(), mode, |c, e, s| {
        let mut body = exec_loop_body(c, || exec_block(c, &mut dw.body, e, s));
        // A `continue` reaches the guard, so the guard reads the joined state.
        eval(c, &mut body.next_step, &mut dw.condition, s);
        body
    })
}

/// `for (init; cond; update) { body }`.
fn exec_for_loop(ctx: &RangeCtx, fl: &mut HirForLoopStmt, mut env: Env, mode: RangeMode) -> Env {
    // The init runs exactly once, before the loop.
    if let Some(init) = &mut fl.init {
        env = exec_stmt(ctx, init, env, mode);
    }
    run_loop(ctx, env, LoopSeeds::none(), mode, |c, e, s| {
        let mut e = e;
        if let Some(cond) = &mut fl.condition {
            eval(c, &mut e, cond, s);
            if condition_is_write_free(cond) {
                narrow_true(c, &mut e, cond);
            }
        }
        let mut body = exec_loop_body(c, || exec_block(c, &mut fl.body, e, s));
        // A `continue` reaches the update, so the update reads the joined state.
        if let Some(update) = &mut fl.update {
            eval(c, &mut body.next_step, update, s);
        }
        body
    })
}

/// `for v of iterable { body }`: a `lo..hi` iterable seeds the induction
/// variable to its range on every round.
fn exec_for_of(ctx: &RangeCtx, fo: &mut HirForOfStmt, mut env: Env, mode: RangeMode) -> Env {
    eval(ctx, &mut env, &mut fo.iterable, mode);
    let written = fo.body.binding_writes().locals;
    let induction = induction_seed(ctx, &env, &fo.pattern, &fo.iterable, &written);
    let ceiling = trip_ceiling(ctx, &env, fo);
    let pins = counter_pins(ctx, &env, fo, ceiling);
    if mode.stamps() {
        stamp_trip_ceiling(fo, ceiling);
    }
    run_loop(
        ctx,
        env,
        LoopSeeds {
            induction,
            pins: &pins,
        },
        mode,
        |c, e, s| exec_loop_body(c, || exec_block(c, &mut fo.body, e, s)),
    )
}

/// What a loop's control fixes on the environment at the head of every round:
/// the `for-of` counter's range and the bound of each counter its body steps.
struct LoopSeeds<'a> {
    induction: Option<(LocalId, Interval)>,
    pins: &'a [CounterPin],
}

impl LoopSeeds<'_> {
    /// No loop control fixes anything: `while`, `do-while` and C-style `for`.
    fn none() -> Self {
        LoopSeeds {
            induction: None,
            pins: &[],
        }
    }

    /// State the seeds on `env`.
    fn confine(&self, ctx: &RangeCtx, env: &mut Env) {
        if let Some((v, iv)) = self.induction {
            env_set(env, ctx, v, iv);
        }
        for pin in self.pins {
            pin.confine(ctx, env);
        }
    }
}

/// Solve a loop to a fixpoint over the environment, then stamp its body
/// once with the converged loop-head invariant and return the post-loop
/// environment.
///
/// `seeds` fix what the loop control owns on every head: a `for-of` counter's
/// range, and the bound of each counter the body steps once per iteration
/// ([`super::counter`]). `transfer` runs one iteration's env effect — what
/// reaches the next iteration, and what `break` carries out; it is
/// called dry (`RangeMode::Measure`) during the fixpoint and once with the
/// caller's mode for the final pass. On cap exhaustion the stamping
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
    seeds: LoopSeeds<'_>,
    mode: RangeMode,
    mut transfer: F,
) -> Env
where
    F: FnMut(&RangeCtx, Env, RangeMode) -> BodyExit,
{
    let mut head = entry.clone();
    seeds.confine(ctx, &mut head);
    let thresholds = ctx.widen_thresholds();
    let fx = iterate_to_fixpoint(head, WIDEN_ROUND_LIMIT, |head| {
        let body_exit = transfer(ctx, head.clone(), RangeMode::Measure).next_step;
        let mut cand = join_env(head, &body_exit);
        if let Some((v, iv)) = seeds.induction {
            env_set(&mut cand, ctx, v, iv);
        }
        // The pins meet the widened head, not the candidate: they are what keeps a
        // stepped counter from widening to ∞, and `head` already satisfies them, so
        // the meet stays above `head` and the chain still ascends.
        let mut next = widen_env(head, &cand, thresholds);
        seeds.confine(ctx, &mut next);
        next
    });
    let mut stamp_head = fx.trusted().unwrap_or_else(Env::new);
    seeds.confine(ctx, &mut stamp_head);
    let exit = transfer(ctx, stamp_head, mode);
    // Post-loop: the zero-iteration path (entry) joined with the body
    // exit and every `break`; the induction variable leaves scope, so it is
    // unconstrained back to ⊤ (which `MapLattice::set` drops from the map).
    // A counter is still inside its pin on the way out: it took at most as many
    // steps as the loop ran.
    let mut post = join_env(&entry, &exit.next_step);
    if let Some(broken) = &exit.broken {
        post = join_env(&post, broken);
    }
    for pin in seeds.pins {
        pin.confine(ctx, &mut post);
    }
    if let Some((v, _)) = seeds.induction {
        post.set(v, Interval::top());
    }
    post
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
    use axle_diagnostics::Span;
    use axle_hir_core::ids::HirNodeId;
    use axle_hir_core::ops::{ArithOp, CmpOp, CompoundOp};
    use axle_hir_core::ty::{HirType, ScalarSignedness};
    use axle_hir_core::verdict::RangeSignedness;
    use axle_interval::{NEG_INF, POS_INF};

    use axle_hir::expr::{HirCmpBinary, HirCompoundExpr, HirLValue, HirRangeBinary};
    use axle_hir::stmt::HirIfStmt;

    use super::*;
    use crate::hir_analyses::range::env::env_get;

    fn ctx() -> RangeCtx {
        RangeCtx::for_test(Default::default())
    }

    /// A `RangeCtx` carrying an explicit widening threshold ladder — the input
    /// `run_loop`'s kernel-fixpoint step reads via `ctx.widen_thresholds()`.
    /// The field is `pub(super)`, so a descendant of `range` sets it on the one
    /// test constructor rather than through a constructor of its own.
    fn ctx_with_thresholds(widen_thresholds: Vec<i128>) -> RangeCtx {
        RangeCtx {
            widen_thresholds,
            ..RangeCtx::for_test(HashSet::new())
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
        // `seed = (seed * 1103515245) % 2147483647`, entered at 12345 — the LCG
        // shape `mod.rs`'s end-to-end test exercises through `HirStmtKind::While`,
        // pinned here at the `run_loop` fixpoint: the modulus threshold in the ladder
        // keeps the widened bound at `M-1` instead of losing it to `+inf`.
        let ctx = ctx_with_thresholds(vec![2147483646]);
        let mut entry = Env::new();
        env_set(&mut entry, &ctx, LocalId::new(0), Interval::constant(12345));
        let result = run_loop(
            &ctx,
            entry,
            LoopSeeds::none(),
            RangeMode::Stamp,
            |c, e, _mode| {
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
            },
        );
        let proven = env_get(&result, &ctx, LocalId::new(0));
        assert!(proven.is_nonneg(), "the LCG seed must stay provably >= 0");
        assert_eq!(proven, Interval::range(0, 2147483646));
    }

    #[test]
    fn test_run_loop_ungrounded_growth_exhausts_cap_and_falls_back_to_top() {
        // A transfer growing the bound by exactly 1 each round, over a threshold
        // ladder dense enough to snap to that value every round (never jumping to
        // +inf early) — the shape that exhausts `WIDEN_ROUND_LIMIT` without two
        // consecutive rounds agreeing, so the head collapses to all-⊤ before the
        // final transfer and the bound is lost rather than stamped stale.
        let ctx = ctx_with_thresholds((1..=64).collect());
        let mut entry = Env::new();
        env_set(&mut entry, &ctx, LocalId::new(0), Interval::constant(0));
        let result = run_loop(
            &ctx,
            entry,
            LoopSeeds::none(),
            RangeMode::Stamp,
            |c, e, _mode| {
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
            },
        );
        assert_eq!(env_get(&result, &ctx, LocalId::new(0)), Interval::top());
    }

    fn remainder_local() -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Local(LocalId::new(0)),
        )
    }

    fn i32_lit(n: i128) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(n),
        )
    }

    /// `if (<lhs> < 0) { m += 17; }` over local 0.
    fn corrected_if(lhs: HirExpr) -> HirStmt {
        let condition = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Bool,
            HirExprKind::CmpBinary(HirCmpBinary {
                op: CmpOp::Less,
                lhs: Box::new(lhs),
                rhs: Box::new(i32_lit(0)),
                unified_ty: HirType::I32,
                signedness: ScalarSignedness::Signed,
            }),
        );
        let correction = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Compound(HirCompoundExpr {
                exactness: Default::default(),
                op: CompoundOp::Arith(ArithOp::Add),
                target: HirLValue::Local(LocalId::new(0)),
                value: Box::new(i32_lit(17)),
            }),
        );
        let then_block = HirBlock::new(
            vec![HirStmt::new(
                HirStmtKind::Expression(correction),
                Span::dummy(),
            )],
            Span::dummy(),
        );
        HirStmt::new(
            HirStmtKind::If(HirIfStmt {
                condition,
                then_block,
                else_arm: None,
            }),
            Span::dummy(),
        )
    }

    fn after_correction(mut stmt: HirStmt) -> Interval {
        let ctx = ctx();
        let mut env = Env::new();
        env_set(&mut env, &ctx, LocalId::new(0), Interval::range(-16, 16));
        let out = exec_stmt(&ctx, &mut stmt, env, RangeMode::Measure);
        env_get(&out, &ctx, LocalId::new(0))
    }

    #[test]
    fn test_exec_if_correcting_a_negative_remainder_lands_in_the_divisor_range() {
        // m in [-16, 16]; the then-branch sees [-16, -1] and adds 17 → [1, 16];
        // the fall-through sees [0, 16]; the join is [0, 16].
        assert_eq!(
            after_correction(corrected_if(remainder_local())),
            Interval::range(0, 16)
        );
    }

    #[test]
    fn test_exec_if_with_a_condition_no_local_names_keeps_the_wide_join() {
        // `m * m < 0` names no local, so neither branch is narrowed: the
        // then-branch adds 17 to the whole of [-16, 16].
        let squared = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::ArithBinary(axle_hir::expr::HirArithBinary {
                div: Default::default(),
                op: ArithOp::Mul,
                lhs: Box::new(remainder_local()),
                rhs: Box::new(remainder_local()),
                unified_ty: HirType::I32,
                signedness: ScalarSignedness::Signed,
                exactness: Default::default(),
            }),
        );
        assert_eq!(
            after_correction(corrected_if(squared)),
            Interval::range(-16, 33)
        );
    }
}
