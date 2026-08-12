//! Read-only interval evaluator for the value-range analysis.
//!
//! Where [`super::eval::eval`] threads the environment through embedded writes
//! and stamps index sites, `eval_pure` just reads the abstract value of a
//! simple sub-expression — the `for-of` range bounds and the right-hand side of
//! a loop guard, where no store is expected. Best-effort and **conservative**:
//! any shape it does not model yields ⊤ (a wider bound), so a bound it returns
//! is never tighter than reality — the property that keeps the induction seed
//! and the guard narrowing sound.
//!
//! That property needs `+ − ×` confined to the result type, exactly as
//! [`super::eval`] confines them: over-approximating the *math* value is not
//! over-approximating the *concrete* one, because Axle integers wrap. With
//! `x : i32` in `[0, i32::MAX]`, the math interval of `x + 1` is
//! `[1, i32::MAX+1]` — which claims the value is positive while the register
//! holds `i32::MIN`. A bound that excludes the value it bounds is not a wider
//! bound, and both consumers here feed index elision.

use crate::hir_analyses::range::env::{env_get, Env};
use crate::hir_analyses::range::tyrange::{fit_or_top, int_type_range};
use crate::hir_analyses::range::RangeCtx;
use axle_hir::{ArithOp, CastKind, HirExpr, HirExprKind};
use axle_sema_kernel::interval::Interval;

/// The abstract interval of `expr` under `env`, without applying any embedded
/// write. Unmodelled shapes and a non-widening cast fall to ⊤.
pub(crate) fn eval_pure(ctx: &RangeCtx, env: &Env, expr: &HirExpr) -> Interval {
    match &expr.kind {
        HirExprKind::IntLiteral(n) => Interval::constant(*n as i128),
        HirExprKind::Local(id) => env_get(env, ctx, *id),
        HirExprKind::ArithBinary(b) => {
            let l = eval_pure(ctx, env, &b.lhs);
            let r = eval_pure(ctx, env, &b.rhs);
            let self_ty_range = int_type_range(&expr.ty);
            match b.op {
                // `+ - *` wrap in two's complement, so the math interval is a
                // sound value bound only when it wholly fits the result type —
                // the same confinement `eval` applies to these three ops.
                ArithOp::Add => fit_or_top(l.add(r), self_ty_range),
                ArithOp::Sub => fit_or_top(l.sub(r), self_ty_range),
                ArithOp::Mul => fit_or_top(l.mul(r), self_ty_range),
                // `x % C`: the remainder magnitude is `< |C|` and follows the
                // dividend's sign, so it fits the operand type and cannot wrap.
                ArithOp::Mod => l.rem_by(r),
                // Same endpoint division `eval` uses; the two evaluators must
                // agree on a bound, or a loop's guard reads one range and its
                // body another.
                ArithOp::Div => fit_or_top(l.div(r), self_ty_range),
            }
        }
        HirExprKind::Cast(c) if matches!(c.kind, CastKind::IntWidening) => {
            eval_pure(ctx, env, &c.expr)
        }
        _ => Interval::top(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hir_analyses::range::env::Env;
    use crate::hir_analyses::range::RangeCtx;
    use axle_diagnostics::Span;
    use axle_hir::{
        HirArithBinary, HirCastExpr, HirExprKind, HirNodeId, HirType, LocalId, ScalarSignedness,
    };
    use std::collections::HashSet;

    fn ctx() -> RangeCtx {
        RangeCtx::for_test(Default::default(), Default::default())
    }

    fn node(kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::dummy(), HirType::I64, kind)
    }

    fn int_lit(n: i64) -> HirExpr {
        node(HirExprKind::IntLiteral(n))
    }

    fn local(id: u32) -> HirExpr {
        node(HirExprKind::Local(LocalId::new(id)))
    }

    fn arith(op: ArithOp, lhs: HirExpr, rhs: HirExpr) -> HirExpr {
        node(HirExprKind::ArithBinary(HirArithBinary {
            div: Default::default(),
            op,
            lhs: Box::new(lhs),
            rhs: Box::new(rhs),
            unified_ty: HirType::I64,
            signedness: ScalarSignedness::Signed,
        }))
    }

    fn env_with(id: u32, iv: Interval) -> Env {
        let mut e = Env::new();
        e.set(LocalId::new(id), iv);
        e
    }

    /// An expression node of an explicit type — the wrap frontier is a
    /// property of the *result type*, so these cases cannot use the `I64`
    /// default `node` builds.
    fn typed_arith(ty: HirType, op: ArithOp, lhs: HirExpr, rhs: HirExpr) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            ty.clone(),
            HirExprKind::ArithBinary(HirArithBinary {
                div: Default::default(),
                op,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
                unified_ty: ty,
                signedness: ScalarSignedness::Signed,
            }),
        )
    }

    fn typed_local(ty: HirType, id: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            ty,
            HirExprKind::Local(LocalId::new(id)),
        )
    }

    /// `x + 1` where `x : i32` is `[0, i32::MAX]`. The math interval is
    /// `[1, i32::MAX+1]`, which does **not** contain the value the register
    /// actually holds: the add wraps to `i32::MIN`. A bound that excludes its
    /// own value is not conservative — it is a licence to elide a guard on a
    /// negative index. The only sound answer is ⊤.
    #[test]
    fn test_eval_pure_add_overflowing_the_result_type_is_top() {
        let x = typed_local(HirType::I32, 0);
        let e = typed_arith(HirType::I32, ArithOp::Add, x, int_lit(1));
        let env = env_with(0, Interval::range(0, i128::from(i32::MAX)));

        assert_eq!(eval_pure(&ctx(), &env, &e), Interval::top());
    }

    /// The frontier's other side: a sum that wholly fits `i32` cannot wrap, so
    /// the interval stands. Without this the fix could be "always ⊤" and every
    /// negative test would still pass.
    #[test]
    fn test_eval_pure_add_fitting_the_result_type_keeps_its_interval() {
        let x = typed_local(HirType::I32, 0);
        let e = typed_arith(HirType::I32, ArithOp::Add, x, int_lit(1));
        let env = env_with(0, Interval::range(0, 10));

        assert_eq!(eval_pure(&ctx(), &env, &e), Interval::range(1, 11));
    }

    /// The same sum in a wider result type does not wrap — the confinement is
    /// per-width, not a blanket cap.
    #[test]
    fn test_eval_pure_add_overflowing_i32_still_fits_an_i64_result() {
        let x = typed_local(HirType::I64, 0);
        let e = typed_arith(HirType::I64, ArithOp::Add, x, int_lit(1));
        let env = env_with(0, Interval::range(0, i128::from(i32::MAX)));

        assert_eq!(
            eval_pure(&ctx(), &env, &e),
            Interval::range(1, i128::from(i32::MAX) + 1)
        );
    }

    /// `x * 2` with `x : i32` in `[0, i32::MAX]` — multiplication wraps the
    /// same way; the rule is not add-specific.
    #[test]
    fn test_eval_pure_mul_overflowing_the_result_type_is_top() {
        let x = typed_local(HirType::I32, 0);
        let e = typed_arith(HirType::I32, ArithOp::Mul, x, int_lit(2));
        let env = env_with(0, Interval::range(0, i128::from(i32::MAX)));

        assert_eq!(eval_pure(&ctx(), &env, &e), Interval::top());
    }

    /// `x - 1` with `x : i32` in `[i32::MIN, 0]` — the low end wraps to
    /// `i32::MAX`, so the interval must not claim the result stays `<= 0`.
    #[test]
    fn test_eval_pure_sub_underflowing_the_result_type_is_top() {
        let x = typed_local(HirType::I32, 0);
        let e = typed_arith(HirType::I32, ArithOp::Sub, x, int_lit(1));
        let env = env_with(0, Interval::range(i128::from(i32::MIN), 0));

        assert_eq!(eval_pure(&ctx(), &env, &e), Interval::top());
    }

    #[test]
    fn test_eval_pure_int_literal_is_the_exact_constant() {
        assert_eq!(
            eval_pure(&ctx(), &Env::new(), &int_lit(8)),
            Interval::constant(8)
        );
    }

    #[test]
    fn test_eval_pure_local_reads_its_env_interval() {
        let e = env_with(0, Interval::range(2, 9));
        assert_eq!(eval_pure(&ctx(), &e, &local(0)), Interval::range(2, 9));
    }

    /// An untracked local is ⊤ — the default that keeps a `for-of` bound or a
    /// loop-guard narrowing from being invented out of nothing.
    #[test]
    fn test_eval_pure_untracked_local_is_top() {
        assert_eq!(eval_pure(&ctx(), &Env::new(), &local(7)), Interval::top());
    }

    /// An address-taken local reads ⊤ even with a stored interval: `eval_pure`
    /// funnels through `env_get`, so it inherits the poison mask rather than
    /// bypassing it with a raw map read.
    #[test]
    fn test_eval_pure_poisoned_local_is_top() {
        let mut poisoned = HashSet::new();
        poisoned.insert(LocalId::new(3));
        let ctx = RangeCtx::for_test(poisoned, Default::default());
        let e = env_with(3, Interval::range(0, 4));
        assert_eq!(eval_pure(&ctx, &e, &local(3)), Interval::top());
    }

    #[test]
    fn test_eval_pure_add_of_two_literals_is_the_sum_interval() {
        assert_eq!(
            eval_pure(
                &ctx(),
                &Env::new(),
                &arith(ArithOp::Add, int_lit(3), int_lit(4))
            ),
            Interval::constant(7)
        );
    }

    #[test]
    fn test_eval_pure_sub_of_ranges_is_the_pointwise_difference() {
        let e = env_with(0, Interval::range(10, 20));
        assert_eq!(
            eval_pure(&ctx(), &e, &arith(ArithOp::Sub, local(0), int_lit(5))),
            Interval::range(5, 15)
        );
    }

    #[test]
    fn test_eval_pure_mul_of_ranges_is_bounded() {
        let e = env_with(0, Interval::range(2, 3));
        assert_eq!(
            eval_pure(&ctx(), &e, &arith(ArithOp::Mul, local(0), int_lit(4))),
            Interval::range(8, 12)
        );
    }

    /// `x % C` with a literal `C` and a non-negative dividend is `[0, C-1]` —
    /// the shape a `for-of` bound like `0..(n % 8)` leans on.
    #[test]
    fn test_eval_pure_mod_by_literal_is_bounded_by_the_modulus() {
        let e = env_with(0, Interval::range(0, 1000));
        assert_eq!(
            eval_pure(&ctx(), &e, &arith(ArithOp::Mod, local(0), int_lit(8))),
            Interval::range(0, 7)
        );
    }

    /// A **non-literal** divisor still bounds the remainder: it follows the
    /// dividend's sign and cannot exceed it, which is `rem_by`'s answer and the
    /// one `eval` gives. The two evaluators must agree on a bound — a loop whose
    /// guard is read by one and whose body is read by the other would otherwise
    /// carry two different ranges for the same value.
    #[test]
    fn test_eval_pure_mod_by_non_literal_divisor_follows_the_dividend() {
        let e = env_with(0, Interval::range(0, 1000));
        assert_eq!(
            eval_pure(&ctx(), &e, &arith(ArithOp::Mod, local(0), local(1))),
            Interval::range(0, 1000)
        );
    }

    /// `Div` divides the endpoints, same as `eval`: `[0, 1000] / 8` is
    /// `[0, 125]`, not the dividend's own bound and not ⊤.
    #[test]
    fn test_eval_pure_div_divides_the_endpoints() {
        let e = env_with(0, Interval::range(0, 1000));
        assert_eq!(
            eval_pure(&ctx(), &e, &arith(ArithOp::Div, local(0), int_lit(8))),
            Interval::range(0, 125)
        );
    }

    /// A widening cast keeps the integer value exactly, so the operand's
    /// interval passes through.
    #[test]
    fn test_eval_pure_int_widening_cast_preserves_the_interval() {
        let e = env_with(0, Interval::range(0, 100));
        let cast = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I64,
            HirExprKind::Cast(HirCastExpr {
                expr: Box::new(local(0)),
                to: HirType::I64,
                kind: CastKind::IntWidening,
                signedness: ScalarSignedness::Signed,
                narrowing_fit: Default::default(),
            }),
        );
        assert_eq!(eval_pure(&ctx(), &e, &cast), Interval::range(0, 100));
    }

    /// The guard direction: a **truncating** cast is NOT a widening, so it
    /// falls through to the `_` arm and reads ⊤ — this evaluator has no
    /// `fit_or_top` to decide whether the operand survives the narrower type,
    /// so it must decline rather than pass the range through.
    #[test]
    fn test_eval_pure_int_truncation_cast_is_top() {
        let e = env_with(0, Interval::range(0, 100));
        let cast = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Cast(HirCastExpr {
                expr: Box::new(local(0)),
                to: HirType::I32,
                kind: CastKind::IntTruncation,
                signedness: ScalarSignedness::Signed,
                narrowing_fit: Default::default(),
            }),
        );
        assert_eq!(eval_pure(&ctx(), &e, &cast), Interval::top());
    }

    /// An unmodelled leaf (a parameter read) is ⊤ — the `_` arm's conservative
    /// default, which is what makes a missed shape a lost optimisation rather
    /// than a wrong bound.
    #[test]
    fn test_eval_pure_param_is_top() {
        let p = node(HirExprKind::Param(axle_hir::ParamId::new(0)));
        assert_eq!(eval_pure(&ctx(), &Env::new(), &p), Interval::top());
    }

    /// A nested expression whose operand is ⊤ propagates ⊤ outward: an
    /// unknown sub-term poisons the whole term, never resolving to a bound.
    #[test]
    fn test_eval_pure_arith_over_unknown_operand_is_top() {
        assert_eq!(
            eval_pure(
                &ctx(),
                &Env::new(),
                &arith(ArithOp::Add, local(7), int_lit(1))
            ),
            Interval::top()
        );
    }
}
