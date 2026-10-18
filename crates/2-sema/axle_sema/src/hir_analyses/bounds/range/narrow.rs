//! Environment refinement by a branch condition.
//!
//! On the edge where a comparison of a local against a value holds, the local
//! sits inside the interval the comparison allows; [`narrow_true`] and
//! [`narrow_false`] meet the environment with it. Only the simple
//! `Local <cmp> expr` shapes (and the `&&` / `||` that combine them) tighten a
//! range; every other condition leaves the environment alone, which is sound —
//! a missed refinement only keeps a wider, still-valid interval.
//!
//! Entry: an environment already past the condition's own evaluation. Exit: the
//! same environment, each named local narrowed by the edge taken. The caller
//! owns the question of whether the condition dominates the edge.

use axle_hir::{CmpOp, HirCmpBinary, HirExpr, HirExprKind, LocalId, LogicOp};

use axle_sema_kernel::interval::{Interval, NEG_INF, POS_INF};

use super::env::{env_get, env_set, Env};
use super::eval_pure::eval_pure;
use super::RangeCtx;

/// Refine `env` under the assumption that `cond` is true — the filter that lets
/// a `while (j < N)` body see `j <= N-1`. Applied where the guard provably
/// dominates the edge (a `while` / `for` head, an `if`'s taken branch), never a
/// `do-while` tail.
pub(super) fn narrow_true(ctx: &RangeCtx, env: &mut Env, cond: &HirExpr) {
    match &cond.kind {
        HirExprKind::LogicBinary(l) if matches!(l.op, LogicOp::And) => {
            // Both conjuncts hold on the taken edge.
            narrow_true(ctx, env, &l.lhs);
            narrow_true(ctx, env, &l.rhs);
        }
        HirExprKind::CmpBinary(c) => narrow_by_comparison(ctx, env, c, c.op),
        _ => {}
    }
}

/// Refine `env` under the assumption that `cond` is false — the edge an `if`
/// without a matching `else` falls through. A false `||` makes both disjuncts
/// false; a false `&&` only says that one of them is, which no single local
/// carries, so it narrows nothing.
pub(super) fn narrow_false(ctx: &RangeCtx, env: &mut Env, cond: &HirExpr) {
    match &cond.kind {
        HirExprKind::LogicBinary(l) if matches!(l.op, LogicOp::Or) => {
            narrow_false(ctx, env, &l.lhs);
            narrow_false(ctx, env, &l.rhs);
        }
        // Over integers only: a float `NaN` makes a comparison and its negation
        // both false.
        HirExprKind::CmpBinary(c) if c.unified_ty.is_integer() => {
            narrow_by_comparison(ctx, env, c, negate_cmp(c.op))
        }
        _ => {}
    }
}

/// Narrow the local a comparison names on one side by `op`, read against the
/// other side — `op` is the comparison's own operator on the true edge and its
/// negation on the false one.
fn narrow_by_comparison(ctx: &RangeCtx, env: &mut Env, c: &HirCmpBinary, op: CmpOp) {
    if let HirExprKind::Local(v) = &c.lhs.kind {
        let bound = eval_pure(ctx, env, &c.rhs);
        narrow_local(env, ctx, *v, op, bound);
    } else if let HirExprKind::Local(v) = &c.rhs.kind {
        let bound = eval_pure(ctx, env, &c.lhs);
        narrow_local(env, ctx, *v, flip_cmp(op), bound);
    }
}

/// Whether evaluating `cond` stores nothing, so a local it names holds the same
/// value after the condition as it was compared at. A narrowing read off a
/// condition that writes (`i++ < n`) would bound the value after the write by
/// a comparison made before it.
pub(super) fn condition_is_write_free(cond: &HirExpr) -> bool {
    match &cond.kind {
        HirExprKind::LogicBinary(l) => {
            condition_is_write_free(&l.lhs) && condition_is_write_free(&l.rhs)
        }
        _ => cond.is_pure_arith_leaf(),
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

/// The comparison that holds exactly when `op` does not, over integers.
fn negate_cmp(op: CmpOp) -> CmpOp {
    match op {
        CmpOp::Less => CmpOp::GreaterEq,
        CmpOp::LessEq => CmpOp::Greater,
        CmpOp::Greater => CmpOp::LessEq,
        CmpOp::GreaterEq => CmpOp::Less,
        CmpOp::Eq => CmpOp::NotEq,
        CmpOp::NotEq => CmpOp::Eq,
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

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir::{HirLogicBinary, HirNodeId, HirType, ScalarSignedness};

    use super::*;

    fn node(ty: HirType, kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::dummy(), ty, kind)
    }

    fn local(id: u32) -> HirExpr {
        node(HirType::I32, HirExprKind::Local(LocalId::new(id)))
    }

    fn lit(n: i128) -> HirExpr {
        node(HirType::I32, HirExprKind::IntLiteral(n))
    }

    fn compare(op: CmpOp, ty: HirType, lhs: HirExpr, rhs: HirExpr) -> HirExpr {
        node(
            HirType::Bool,
            HirExprKind::CmpBinary(HirCmpBinary {
                op,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
                unified_ty: ty,
                signedness: ScalarSignedness::Signed,
            }),
        )
    }

    fn either(op: LogicOp, lhs: HirExpr, rhs: HirExpr) -> HirExpr {
        node(
            HirType::Bool,
            HirExprKind::LogicBinary(HirLogicBinary {
                op,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
            }),
        )
    }

    fn ctx() -> RangeCtx {
        RangeCtx::for_test(Default::default())
    }

    /// An environment holding local 0 at `[-16, 16]`, a remainder by 17.
    fn remainder_env(ctx: &RangeCtx) -> Env {
        let mut env = Env::new();
        env_set(&mut env, ctx, LocalId::new(0), Interval::range(-16, 16));
        env
    }

    fn value(env: &Env, ctx: &RangeCtx) -> Interval {
        env_get(env, ctx, LocalId::new(0))
    }

    #[test]
    fn test_narrow_true_less_than_zero_keeps_the_negative_half() {
        let ctx = ctx();
        let mut env = remainder_env(&ctx);
        narrow_true(
            &ctx,
            &mut env,
            &compare(CmpOp::Less, HirType::I32, local(0), lit(0)),
        );
        assert_eq!(value(&env, &ctx), Interval::range(-16, -1));
    }

    #[test]
    fn test_narrow_false_less_than_zero_keeps_the_non_negative_half() {
        let ctx = ctx();
        let mut env = remainder_env(&ctx);
        narrow_false(
            &ctx,
            &mut env,
            &compare(CmpOp::Less, HirType::I32, local(0), lit(0)),
        );
        assert_eq!(value(&env, &ctx), Interval::range(0, 16));
    }

    #[test]
    fn test_narrow_false_reads_a_mirrored_comparison() {
        // `0 > m` is false exactly when `m >= 0`.
        let ctx = ctx();
        let mut env = remainder_env(&ctx);
        narrow_false(
            &ctx,
            &mut env,
            &compare(CmpOp::Greater, HirType::I32, lit(0), local(0)),
        );
        assert_eq!(value(&env, &ctx), Interval::range(0, 16));
    }

    #[test]
    fn test_narrow_false_of_a_disjunction_narrows_by_both_disjuncts() {
        let ctx = ctx();
        let mut env = remainder_env(&ctx);
        let cond = either(
            LogicOp::Or,
            compare(CmpOp::Less, HirType::I32, local(0), lit(2)),
            compare(CmpOp::Greater, HirType::I32, local(0), lit(9)),
        );
        narrow_false(&ctx, &mut env, &cond);
        assert_eq!(value(&env, &ctx), Interval::range(2, 9));
    }

    #[test]
    fn test_narrow_false_of_a_conjunction_narrows_nothing() {
        let ctx = ctx();
        let mut env = remainder_env(&ctx);
        let cond = either(
            LogicOp::And,
            compare(CmpOp::Less, HirType::I32, local(0), lit(2)),
            compare(CmpOp::Greater, HirType::I32, local(0), lit(9)),
        );
        narrow_false(&ctx, &mut env, &cond);
        assert_eq!(value(&env, &ctx), Interval::range(-16, 16));
    }

    #[test]
    fn test_narrow_false_of_a_float_comparison_narrows_nothing() {
        // `NaN < 0.0` and `NaN >= 0.0` are both false: the negation is not the
        // complement, so the false edge says nothing about the operand.
        let ctx = ctx();
        let mut env = remainder_env(&ctx);
        narrow_false(
            &ctx,
            &mut env,
            &compare(CmpOp::Less, HirType::F64, local(0), lit(0)),
        );
        assert_eq!(value(&env, &ctx), Interval::range(-16, 16));
    }

    #[test]
    fn test_condition_is_write_free_rejects_a_condition_that_stores() {
        use axle_hir::{HirAssignExpr, HirLValue};
        let pure = compare(CmpOp::Less, HirType::I32, local(0), lit(0));
        assert!(condition_is_write_free(&pure));
        let store = node(
            HirType::I32,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Local(LocalId::new(0)),
                value: Box::new(lit(3)),
            }),
        );
        let writing = compare(CmpOp::Less, HirType::I32, store, lit(4));
        assert!(!condition_is_write_free(&writing));
    }
}
