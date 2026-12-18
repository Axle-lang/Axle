//! The loop forms of the range interpreter: `while`, `do-while`, `for` and
//! `for-of`, each run to a widened fixpoint before its body is stamped.
//!
//! Entry: a loop statement and the environment before it. Exit: the
//! environment after the loop — the join of the guard-false states and every
//! `break` — with, in `RangeMode::Stamp`, the body stamped under the converged
//! loop-head invariant.

use std::collections::HashSet;

use axle_hir_core::ids::LocalId;
use axle_interval::Interval;

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::stmt::{HirDoWhileStmt, HirForLoopStmt, HirForOfStmt, HirForPattern, HirWhileStmt};

use axle_sema_kernel::dataflow::iterate_to_fixpoint;

use super::interp::{exec_block, exec_stmt};
use crate::hir_analyses::range::counter::{
    counter_pins, stamp_trip_ceiling, trip_ceiling, CounterPin,
};
use crate::hir_analyses::range::env::{env_set, join_env, widen_env, Env};
use crate::hir_analyses::range::eval::eval;
use crate::hir_analyses::range::eval_pure::eval_pure;
use crate::hir_analyses::range::jumps::{exec_loop_body, BodyExit};
use crate::hir_analyses::range::narrow::{condition_is_write_free, narrow_true};
use crate::hir_analyses::range::{loop_guard, RangeCtx, RangeMode};

/// Fixpoint round cap. Under the 0-threshold widening each tracked
/// endpoint moves at most a few times, so a real loop converges well
/// within this bound; exhausting it falls back to the ⊤ environment
/// (every index stays `Checked` — sound, just unoptimised).
const WIDEN_ROUND_LIMIT: u32 = 32;

/// `while (cond) { body }`: the guard is tested before every iteration, and the
/// intervals of its operands are filed for `short_trip` on the stamping round.
pub(super) fn exec_while(ctx: &RangeCtx, w: &mut HirWhileStmt, env: Env, mode: RangeMode) -> Env {
    let first_test = loop_guard::entry_operands(ctx, &env, &mut w.condition, mode);
    run_loop(ctx, env, LoopSeeds::none(), mode, |c, mut e, s| {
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
pub(super) fn exec_do_while(
    ctx: &RangeCtx,
    dw: &mut HirDoWhileStmt,
    env: Env,
    mode: RangeMode,
) -> Env {
    run_loop(ctx, env, LoopSeeds::none(), mode, |c, e, s| {
        let mut body = exec_loop_body(c, || exec_block(c, &mut dw.body, e, s));
        // A `continue` reaches the guard, so the guard reads the joined state.
        eval(c, &mut body.next_step, &mut dw.condition, s);
        body
    })
}

/// `for (init; cond; update) { body }`.
pub(super) fn exec_for_loop(
    ctx: &RangeCtx,
    fl: &mut HirForLoopStmt,
    mut env: Env,
    mode: RangeMode,
) -> Env {
    // The init runs exactly once, before the loop.
    if let Some(init) = &mut fl.init {
        env = exec_stmt(ctx, init, env, mode);
    }
    run_loop(ctx, env, LoopSeeds::none(), mode, |c, mut e, s| {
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
pub(super) fn exec_for_of(
    ctx: &RangeCtx,
    fo: &mut HirForOfStmt,
    mut env: Env,
    mode: RangeMode,
) -> Env {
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
pub(super) struct LoopSeeds<'a> {
    induction: Option<(LocalId, Interval)>,
    pins: &'a [CounterPin],
}

impl LoopSeeds<'_> {
    /// No loop control fixes anything: `while`, `do-while` and C-style `for`.
    pub(super) fn none() -> Self {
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
pub(super) fn run_loop<F>(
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
        env_set(&mut post, ctx, v, Interval::top());
    }
    post
}

/// The `[lo, hi-1]` (exclusive) / `[lo, hi]` (inclusive) interval a
/// `for v of lo..hi` binds to `v`, or `None` when the iterable is not a
/// literal-shaped range, the bounds are unknown, or the loop body writes
/// `v` (which would break the loop-control range assumption).
pub(super) fn induction_seed(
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
    use std::collections::HashSet;

    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, LocalId};
    use axle_hir_core::ty::HirType;
    use axle_hir_core::verdict::RangeSignedness;
    use axle_interval::{NEG_INF, POS_INF};

    use axle_hir::expr::{HirExpr, HirExprKind, HirRangeBinary};
    use axle_hir::stmt::HirForPattern;

    use super::*;
    use crate::hir_analyses::range::env::env_get;
    use crate::hir_analyses::range::jumps::BodyExit;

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
}
