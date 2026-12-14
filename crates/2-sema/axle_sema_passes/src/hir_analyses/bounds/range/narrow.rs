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

use axle_hir_core::ids::LocalId;
use axle_hir_core::ops::{CmpOp, LogicOp};
use axle_interval::{Interval, NEG_INF, POS_INF};

use axle_hir::expr::{HirCmpBinary, HirExpr, HirExprKind};

use axle_sema_facts::int::ty_range::int_type_range;

use super::env::{env_get, env_set, param_slot, Env};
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
        // Over integers only, as the false edge is: a float interval is not a
        // value the environment holds, and `!=` on a `NaN` is true.
        HirExprKind::CmpBinary(c) if c.unified_ty.is_integer() => {
            narrow_by_comparison(ctx, env, c, c.op)
        }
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
    if let Some(slot) = narrowable_slot(ctx, &c.lhs) {
        let bound = bound_within_type(eval_pure(ctx, env, &c.rhs), &c.rhs);
        narrow_local(env, ctx, slot, op, bound);
    } else if let Some(slot) = narrowable_slot(ctx, &c.rhs) {
        let bound = bound_within_type(eval_pure(ctx, env, &c.lhs), &c.lhs);
        narrow_local(env, ctx, slot, op.mirrored(), bound);
    }
}

/// The interval a comparison's other side is read at: what the analysis knows
/// of it, met with the window its type holds. A value of a machine integer type
/// never leaves that window, so a bound the environment lost (an unknown local
/// is ⊤) still caps the narrowed side: `i < n` over an `i32` `n` leaves `i` at
/// most `i32::MAX - 1`, the fact that lets the `i + 1` of the loop body fit.
fn bound_within_type(bound: Interval, side: &HirExpr) -> Interval {
    match int_type_range(&side.ty) {
        Some(window) => bound.meet(window),
        None => bound,
    }
}

/// The environment key of the binding `operand` reads, when a guard can narrow
/// it: a local, or a parameter the body never writes (its slot, see
/// [`param_slot`]).
fn narrowable_slot(ctx: &RangeCtx, operand: &HirExpr) -> Option<LocalId> {
    if let HirExprKind::Local(local) = &operand.kind {
        return Some(*local);
    }

    let HirExprKind::Param(param) = &operand.kind else {
        return None;
    };

    match ctx.writes_param(*param) {
        true => None,
        false => param_slot(*param),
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
///
/// The held value is first met with the local's type window: after a loop's
/// join it can be wider than the type, and `n > 1` alone would leave
/// `[2, +∞)`, which `env_set` cannot store inside the width and records as ⊤.
/// Within the window the same guard leaves `[2, MAX]`.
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

    let held = env_get(env, ctx, v);
    let within_type = match ctx.local_range(v) {
        Some(window) => held.meet(window),
        None => held,
    };
    env_set(env, ctx, v, within_type.meet(constraint));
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
    use axle_hir_core::ids::HirNodeId;
    use axle_hir_core::ty::{HirType, ScalarSignedness};
    use axle_hir_core::verdict::BoundsCheckPolicy;

    use axle_hir::expr::HirLogicBinary;
    use axle_hir::visitor::{walk_hir_expr, HirVisit};

    use crate::tests::analyze_code_without_transforms;
    use crate::Transform;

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
    fn test_narrow_true_of_a_float_comparison_narrows_nothing() {
        // A float local carries no integer interval a bound could meet, and a
        // `!=` over a `NaN` is true, so the taken edge states nothing either.
        let ctx = ctx();
        let mut env = remainder_env(&ctx);
        narrow_true(
            &ctx,
            &mut env,
            &compare(CmpOp::Less, HirType::F64, local(0), lit(0)),
        );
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
        use axle_hir::expr::{HirAssignExpr, HirLValue};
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

    /// An environment holding local 0 at `x` and local 1 at `n`.
    fn two_locals(ctx: &RangeCtx, x: Interval, n: Interval) -> Env {
        let mut env = Env::new();
        env_set(&mut env, ctx, LocalId::new(0), x);
        env_set(&mut env, ctx, LocalId::new(1), n);
        env
    }

    fn value_of(env: &Env, ctx: &RangeCtx, id: u32) -> Interval {
        env_get(env, ctx, LocalId::new(id))
    }

    /// `x <= n` with `n` in `[3, 9]`: the true edge caps `x` at the bound's
    /// largest value, not its smallest.
    #[test]
    fn test_narrow_true_less_equal_against_a_range_bounds_by_its_upper_end() {
        let ctx = ctx();
        let mut env = two_locals(&ctx, Interval::range(0, 100), Interval::range(3, 9));
        let cond = compare(CmpOp::LessEq, HirType::I32, local(0), local(1));
        narrow_true(&ctx, &mut env, &cond);
        assert_eq!(value_of(&env, &ctx, 0), Interval::range(0, 9));
    }

    /// `x > n` with `n` in `[3, 9]`: the strict edge starts one above the bound's
    /// smallest value.
    #[test]
    fn test_narrow_true_greater_than_a_range_bounds_from_its_lower_end_exclusively() {
        let ctx = ctx();
        let mut env = two_locals(&ctx, Interval::range(0, 100), Interval::range(3, 9));
        let cond = compare(CmpOp::Greater, HirType::I32, local(0), local(1));
        narrow_true(&ctx, &mut env, &cond);
        assert_eq!(value_of(&env, &ctx, 0), Interval::range(4, 100));
    }

    /// `x >= n` with `n` in `[3, 9]`: the non-strict edge starts at the bound's
    /// smallest value, so the `+1` of the strict form must not apply.
    #[test]
    fn test_narrow_true_greater_equal_against_a_range_bounds_from_its_lower_end() {
        let ctx = ctx();
        let mut env = two_locals(&ctx, Interval::range(0, 100), Interval::range(3, 9));
        let cond = compare(CmpOp::GreaterEq, HirType::I32, local(0), local(1));
        narrow_true(&ctx, &mut env, &cond);
        assert_eq!(value_of(&env, &ctx, 0), Interval::range(3, 100));
    }

    /// `x < n` with `n` in `[3, 9]`: the strict edge stops one below the bound's
    /// largest value.
    #[test]
    fn test_narrow_true_less_than_a_range_bounds_below_its_upper_end_exclusively() {
        let ctx = ctx();
        let mut env = two_locals(&ctx, Interval::range(0, 100), Interval::range(3, 9));
        let cond = compare(CmpOp::Less, HirType::I32, local(0), local(1));
        narrow_true(&ctx, &mut env, &cond);
        assert_eq!(value_of(&env, &ctx, 0), Interval::range(0, 8));
    }

    /// `5 < x` names the local on the right: the comparison is read as `x > 5`,
    /// so `x` starts at six. Read unflipped it would cap `x` at four.
    #[test]
    fn test_narrow_true_literal_on_the_left_flips_a_strict_comparison() {
        let ctx = ctx();
        let mut env = two_locals(&ctx, Interval::range(0, 100), Interval::range(0, 0));
        let cond = compare(CmpOp::Less, HirType::I32, lit(5), local(0));
        narrow_true(&ctx, &mut env, &cond);
        assert_eq!(value_of(&env, &ctx, 0), Interval::range(6, 100));
    }

    /// `5 >= x` is `x <= 5`: the non-strict flip caps `x` at five itself.
    #[test]
    fn test_narrow_true_literal_on_the_left_flips_a_non_strict_comparison() {
        let ctx = ctx();
        let mut env = two_locals(&ctx, Interval::range(0, 100), Interval::range(0, 0));
        let cond = compare(CmpOp::GreaterEq, HirType::I32, lit(5), local(0));
        narrow_true(&ctx, &mut env, &cond);
        assert_eq!(value_of(&env, &ctx, 0), Interval::range(0, 5));
    }

    /// `!=` cannot tighten a contiguous interval, so the local keeps its range
    /// whatever the bound is.
    #[test]
    fn test_narrow_true_not_equal_narrows_nothing() {
        let ctx = ctx();
        let mut env = two_locals(&ctx, Interval::range(0, 100), Interval::range(3, 9));
        let cond = compare(CmpOp::NotEq, HirType::I32, local(0), local(1));
        narrow_true(&ctx, &mut env, &cond);
        assert_eq!(value_of(&env, &ctx, 0), Interval::range(0, 100));
    }

    /// `x == n` pins `x` to the bound it is compared with.
    #[test]
    fn test_narrow_true_equal_pins_the_local_to_the_bound() {
        let ctx = ctx();
        let mut env = two_locals(&ctx, Interval::range(0, 100), Interval::range(2, 5));
        let cond = compare(CmpOp::Eq, HirType::I32, local(0), local(1));
        narrow_true(&ctx, &mut env, &cond);
        assert_eq!(value_of(&env, &ctx, 0), Interval::range(2, 5));
    }

    /// Both conjuncts of a true `&&` narrow: a left conjunct that names only `x`
    /// must not stop the right one from narrowing `n`.
    #[test]
    fn test_narrow_true_conjunction_narrows_both_conjuncts() {
        let ctx = ctx();
        let mut env = two_locals(&ctx, Interval::range(0, 100), Interval::range(0, 100));
        let cond = either(
            LogicOp::And,
            compare(CmpOp::Less, HirType::I32, local(0), lit(8)),
            compare(CmpOp::GreaterEq, HirType::I32, local(1), lit(2)),
        );
        narrow_true(&ctx, &mut env, &cond);
        assert_eq!(value_of(&env, &ctx, 0), Interval::range(0, 7));
        assert_eq!(value_of(&env, &ctx, 1), Interval::range(2, 100));
    }

    /// A true `||` says only that one disjunct holds, which no single local
    /// carries: the true edge narrows nothing. Narrowing by both would empty `x`.
    #[test]
    fn test_narrow_true_disjunction_narrows_nothing() {
        let ctx = ctx();
        let mut env = remainder_env(&ctx);
        let cond = either(
            LogicOp::Or,
            compare(CmpOp::Less, HirType::I32, local(0), lit(2)),
            compare(CmpOp::Greater, HirType::I32, local(0), lit(9)),
        );
        narrow_true(&ctx, &mut env, &cond);
        assert_eq!(value(&env, &ctx), Interval::range(-16, 16));
    }

    /// The false edge of `x >= 0` is `x < 0`: the negation must flip the operator,
    /// not keep it.
    #[test]
    fn test_narrow_false_greater_equal_keeps_the_negative_half() {
        let ctx = ctx();
        let mut env = remainder_env(&ctx);
        let cond = compare(CmpOp::GreaterEq, HirType::I32, local(0), lit(0));
        narrow_false(&ctx, &mut env, &cond);
        assert_eq!(value(&env, &ctx), Interval::range(-16, -1));
    }

    /// The false edge of `x == 3` is not a single value: nothing is narrowed.
    #[test]
    fn test_narrow_false_equal_narrows_nothing() {
        let ctx = ctx();
        let mut env = remainder_env(&ctx);
        let cond = compare(CmpOp::Eq, HirType::I32, local(0), lit(3));
        narrow_false(&ctx, &mut env, &cond);
        assert_eq!(value(&env, &ctx), Interval::range(-16, 16));
    }

    /// The false edge of `x != 3` is `x == 3`, which pins the local.
    #[test]
    fn test_narrow_false_not_equal_pins_the_local_to_the_literal() {
        let ctx = ctx();
        let mut env = remainder_env(&ctx);
        let cond = compare(CmpOp::NotEq, HirType::I32, local(0), lit(3));
        narrow_false(&ctx, &mut env, &cond);
        assert_eq!(value(&env, &ctx), Interval::constant(3));
    }

    /// The false edge of `x > 3` is `x <= 3`, which keeps everything at or below
    /// three.
    #[test]
    fn test_narrow_false_greater_than_keeps_the_non_positive_part() {
        let ctx = ctx();
        let mut env = remainder_env(&ctx);
        let cond = compare(CmpOp::Greater, HirType::I32, local(0), lit(3));
        narrow_false(&ctx, &mut env, &cond);
        assert_eq!(value(&env, &ctx), Interval::range(-16, 3));
    }

    /// The false edge of `x <= 3` is `x > 3`: the part above the bound starts at
    /// four.
    #[test]
    fn test_narrow_false_less_equal_keeps_the_part_above_the_bound() {
        let ctx = ctx();
        let mut env = remainder_env(&ctx);
        let cond = compare(CmpOp::LessEq, HirType::I32, local(0), lit(3));
        narrow_false(&ctx, &mut env, &cond);
        assert_eq!(value(&env, &ctx), Interval::range(4, 16));
    }

    /// The false edge of `x < n` with `n` in `[3, 9]` is `x >= n`, which keeps
    /// the part at or above the bound's smallest value.
    #[test]
    fn test_narrow_false_less_than_a_local_bound_keeps_the_part_at_or_above_it() {
        let ctx = ctx();
        let mut env = two_locals(&ctx, Interval::range(0, 100), Interval::range(3, 9));
        let cond = compare(CmpOp::Less, HirType::I32, local(0), local(1));
        narrow_false(&ctx, &mut env, &cond);
        assert_eq!(value_of(&env, &ctx, 0), Interval::range(3, 100));
    }

    /// A disjunction holding a store is not write-free, whichever side stores.
    #[test]
    fn test_condition_is_write_free_disjunction_with_a_store_is_not_write_free() {
        use axle_hir::expr::{HirAssignExpr, HirLValue};
        let store = node(
            HirType::I32,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Local(LocalId::new(0)),
                value: Box::new(lit(3)),
            }),
        );
        let cond = either(
            LogicOp::Or,
            compare(CmpOp::Less, HirType::I32, local(0), lit(0)),
            compare(CmpOp::Less, HirType::I32, store, lit(4)),
        );
        assert!(!condition_is_write_free(&cond));
    }

    /// The twin: a disjunction of two pure comparisons writes nothing, so the
    /// `if` that holds it may narrow.
    #[test]
    fn test_condition_is_write_free_disjunction_of_pure_compares_is_write_free() {
        let cond = either(
            LogicOp::Or,
            compare(CmpOp::Less, HirType::I32, local(0), lit(0)),
            compare(CmpOp::Greater, HirType::I32, local(0), lit(9)),
        );
        assert!(condition_is_write_free(&cond));
    }

    /// The bounds policy of every `arr[i]` read in `function` of `source`,
    /// lowered through the front end with inlining and vectorisation held off.
    struct IndexReads(Vec<BoundsCheckPolicy>);

    impl HirVisit for IndexReads {
        fn visit_expr(&mut self, expr: &HirExpr) {
            if let HirExprKind::Index(i) = &expr.kind {
                self.0.push(i.check.value);
            }
            walk_hir_expr(self, expr);
        }
    }

    fn index_read_checks(source: &str, function: &str) -> Vec<BoundsCheckPolicy> {
        let program = analyze_code_without_transforms(
            source,
            &[Transform::AutoVectorize, Transform::InlineTrivial],
        )
        .expect("the fixture compiles");
        let f = program
            .functions
            .iter()
            .find(|f| f.name == function)
            .unwrap_or_else(|| panic!("no function named {function}"));
        let mut reads = IndexReads(Vec::new());
        reads.visit_block(&f.body);
        reads.0
    }

    /// `i` enters the loop at 50 on one path, and the guard both tests `i` against
    /// `n` and writes `n` to 2. The comparison reads the old `n` (100), so `i = 50`
    /// runs the body, where `arr[50]` is out of bounds. The body's read is refined
    /// only by the post-write `n`, which is why the guard must not narrow.
    #[test]
    fn test_narrow_while_guard_writing_its_bound_keeps_the_index_checked() {
        let checks = index_read_checks(
            r#"fn f(flag : bool) : i32 {
                   let arr : i32[8] = i32[8](0);
                   var i : i32 = 0;
                   var n : i32 = 100;
                   var out : i32 = 0;
                   if (flag) { i = 50; }
                   while (i < n && (n = 2) > 0) {
                       out = out + arr[i];
                       i = i + 1;
                   }
                   return out;
               }"#,
            "f",
        );
        assert_eq!(checks, vec![BoundsCheckPolicy::Checked]);
    }

    /// The twin: the same narrowing with no write in the guard. The bound is a
    /// constant, the guard is write-free, and the body's read is inside `[0, 2)`
    /// on every iteration. The extra conditional write keeps the counted-loop
    /// shape from proving the same thing, so the elision is the narrowing's.
    #[test]
    fn test_narrow_while_guard_without_a_write_bounds_the_body_index() {
        let checks = index_read_checks(
            r#"fn f(flag : bool) : i32 {
                   let arr : i32[8] = i32[8](0);
                   var i : i32 = 0;
                   let n : i32 = 2;
                   var out : i32 = 0;
                   while (i < n) {
                       out = out + arr[i];
                       if (flag) { i = i + 0; }
                       i = i + 1;
                   }
                   return out;
               }"#,
            "f",
        );
        assert_eq!(checks, vec![BoundsCheckPolicy::Elided]);
    }
}
