//! The remainder spelled out: `x - (x / d) * d`.
//!
//! Truncated division leaves `x == (x / d) * d + x % d`, with `|(x / d) * d| <=
//! |x|`, so the product never wraps and the difference is exactly `x % d`. The
//! interval domain sees three operations whose product and difference it cannot
//! relate — `x - q * d` over an unbounded `x` is unbounded — while the
//! remainder it reads off the divisor. Recognising the spelling lets the
//! evaluator ask the question it can answer.
//!
//! The recognition is structural and refuses anything it cannot see to be the
//! same value read three times: the dividend and the divisor are pure leaves
//! (a binding, a parameter, a literal), so no write sits between the reads, and
//! every operand and every operation has the one integer type, so no widening or
//! narrowing separates the three uses.

use axle_hir_core::ops::ArithOp;
use axle_interval::Interval;

use axle_hir::expr::{HirArithBinary, HirExpr, HirExprKind};

use axle_sema_facts::int::transfers;

use super::env::Env;
use super::eval_pure::eval_pure;
use super::RangeCtx;

/// The interval of the binary `arith` over operands `lhs` and `rhs`, the
/// remainder read off when it spells `x - (x / d) * d`.
///
/// A meet, not a replacement: both intervals bound the same value, so the
/// tighter of the two is sound and the general transfer stays the fallback.
pub(super) fn arith_binary(
    ctx: &RangeCtx,
    env: &Env,
    arith: &HirArithBinary,
    (lhs, rhs): (Interval, Interval),
    ty_range: Option<Interval>,
) -> Interval {
    let general = transfers::arith_binary(arith.op, lhs, rhs, ty_range)
        .meet(ctx.expression_facts.held(ctx, env, arith));
    match spelled_divisor(arith) {
        Some(divisor) => general.meet(lhs.rem_by(eval_pure(ctx, env, divisor))),
        None => general,
    }
}

/// The divisor of `sub` when it is `x - (x / d) * d` (the product in either
/// operand order) over one integer type.
fn spelled_divisor(sub: &HirArithBinary) -> Option<&HirExpr> {
    if sub.op != ArithOp::Sub || !sub.unified_ty.is_integer() {
        return None;
    }
    let HirExprKind::ArithBinary(product) = &sub.rhs.kind else {
        return None;
    };
    if product.op != ArithOp::Mul {
        return None;
    }
    let (quotient, factor) = match (&product.lhs.kind, &product.rhs.kind) {
        (HirExprKind::ArithBinary(_), _) => (&product.lhs, &product.rhs),
        (_, HirExprKind::ArithBinary(_)) => (&product.rhs, &product.lhs),
        _ => return None,
    };
    let HirExprKind::ArithBinary(division) = &quotient.kind else {
        return None;
    };
    let same_value_three_times = division.op == ArithOp::Div
        && sub.lhs.is_pure_leaf()
        && sub.lhs.same_pure_leaf(&division.lhs)
        && division.rhs.same_pure_leaf(factor);
    let one_type = [
        &sub.lhs.ty,
        &product.unified_ty,
        &division.unified_ty,
        &division.lhs.ty,
        &division.rhs.ty,
        &factor.ty,
    ]
    .iter()
    .all(|ty| **ty == sub.unified_ty);
    (same_value_three_times && one_type).then_some(&*division.rhs)
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, LocalId};
    use axle_hir_core::ty::{HirType, ScalarSignedness};

    use super::*;
    use crate::hir_analyses::range::env::env_set;

    fn node(ty: HirType, kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::dummy(), ty, kind)
    }

    fn local(id: u32, ty: HirType) -> HirExpr {
        node(ty, HirExprKind::Local(LocalId::new(id)))
    }

    fn lit(n: i128, ty: HirType) -> HirExpr {
        node(ty, HirExprKind::IntLiteral(n))
    }

    fn arith(op: ArithOp, ty: HirType, lhs: HirExpr, rhs: HirExpr) -> HirExpr {
        node(
            ty.clone(),
            HirExprKind::ArithBinary(HirArithBinary {
                div: Default::default(),
                op,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
                unified_ty: ty,
                signedness: ScalarSignedness::Signed,
                exactness: Default::default(),
            }),
        )
    }

    /// `x - (x / d) * d` over `ty`, with the leaves chosen by the caller.
    fn spelled(ty: HirType, x: HirExpr, x_again: HirExpr, d: HirExpr, d_again: HirExpr) -> HirExpr {
        let quotient = arith(ArithOp::Div, ty.clone(), x_again, d);
        let product = arith(ArithOp::Mul, ty.clone(), quotient, d_again);
        arith(ArithOp::Sub, ty, x, product)
    }

    fn refined(expr: &HirExpr, ctx: &RangeCtx, env: &Env, dividend: Interval) -> Interval {
        let HirExprKind::ArithBinary(sub) = &expr.kind else {
            panic!("the fixture is an arithmetic node");
        };
        arith_binary(ctx, env, sub, (dividend, Interval::top()), None)
    }

    fn ctx() -> RangeCtx {
        RangeCtx::for_test(Default::default())
    }

    #[test]
    fn test_arith_binary_spelled_remainder_by_a_literal_is_bounded_by_the_divisor() {
        let ty = HirType::I32;
        let expr = spelled(
            ty.clone(),
            local(0, ty.clone()),
            local(0, ty.clone()),
            lit(17, ty.clone()),
            lit(17, ty),
        );
        let iv = refined(&expr, &ctx(), &Env::new(), Interval::top());
        assert_eq!(iv, Interval::range(-16, 16));
    }

    #[test]
    fn test_arith_binary_divisor_local_bound_to_a_constant_is_read_from_the_env() {
        let ty = HirType::I32;
        let ctx = ctx();
        let mut env = Env::new();
        env_set(&mut env, &ctx, LocalId::new(1), Interval::constant(17));
        let expr = spelled(
            ty.clone(),
            local(0, ty.clone()),
            local(0, ty.clone()),
            local(1, ty.clone()),
            local(1, ty),
        );
        assert_eq!(
            refined(&expr, &ctx, &env, Interval::range(0, 1000)),
            Interval::range(0, 16)
        );
    }

    #[test]
    fn test_arith_binary_a_different_dividend_is_not_a_remainder() {
        let ty = HirType::I32;
        let expr = spelled(
            ty.clone(),
            local(0, ty.clone()),
            local(2, ty.clone()),
            lit(17, ty.clone()),
            lit(17, ty),
        );
        assert_eq!(
            refined(&expr, &ctx(), &Env::new(), Interval::top()),
            Interval::top()
        );
    }

    #[test]
    fn test_arith_binary_a_different_factor_is_not_a_remainder() {
        let ty = HirType::I32;
        let expr = spelled(
            ty.clone(),
            local(0, ty.clone()),
            local(0, ty.clone()),
            lit(17, ty.clone()),
            lit(16, ty),
        );
        assert_eq!(
            refined(&expr, &ctx(), &Env::new(), Interval::top()),
            Interval::top()
        );
    }

    #[test]
    fn test_arith_binary_mixed_widths_are_not_a_remainder() {
        let expr = spelled(
            HirType::I64,
            local(0, HirType::I32),
            local(0, HirType::I32),
            lit(17, HirType::I32),
            lit(17, HirType::I32),
        );
        assert_eq!(
            refined(&expr, &ctx(), &Env::new(), Interval::top()),
            Interval::top()
        );
    }

    #[test]
    fn test_arith_binary_a_sum_is_not_a_remainder() {
        let ty = HirType::I32;
        let quotient = arith(
            ArithOp::Div,
            ty.clone(),
            local(0, ty.clone()),
            lit(17, ty.clone()),
        );
        let product = arith(ArithOp::Mul, ty.clone(), quotient, lit(17, ty.clone()));
        let expr = arith(ArithOp::Add, ty.clone(), local(0, ty), product);
        assert_eq!(
            refined(&expr, &ctx(), &Env::new(), Interval::top()),
            Interval::top()
        );
    }

    /// `x - 17 * (x / 17)`: the product written divisor-first is the same
    /// remainder, so its divisor is read from the literal on the left.
    #[test]
    fn test_arith_binary_product_written_divisor_first_is_a_remainder() {
        let ty = HirType::I32;
        let quotient = arith(
            ArithOp::Div,
            ty.clone(),
            local(0, ty.clone()),
            lit(17, ty.clone()),
        );
        let product = arith(ArithOp::Mul, ty.clone(), lit(17, ty.clone()), quotient);
        let expr = arith(ArithOp::Sub, ty.clone(), local(0, ty.clone()), product);
        assert_eq!(
            refined(&expr, &ctx(), &Env::new(), Interval::top()),
            Interval::range(-16, 16)
        );
    }

    /// A negative literal divisor bounds the remainder by its magnitude, so the
    /// non-negative dividend `[0, 1000]` leaves `[0, 16]`. A magnitude read as
    /// `-18` would empty the interval.
    #[test]
    fn test_arith_binary_negative_literal_divisor_bounds_by_its_magnitude() {
        let ty = HirType::I32;
        let expr = spelled(
            ty.clone(),
            local(0, ty.clone()),
            local(0, ty.clone()),
            lit(-17, ty.clone()),
            lit(-17, ty),
        );
        assert_eq!(
            refined(&expr, &ctx(), &Env::new(), Interval::range(0, 1000)),
            Interval::range(0, 16)
        );
    }

    /// A divisor of one leaves no remainder at all: `x - (x / 1) * 1` is zero.
    /// A bound of `|d|` instead of `|d| - 1` would leave `[-1, 1]`.
    #[test]
    fn test_arith_binary_divisor_one_leaves_no_remainder() {
        let ty = HirType::I32;
        let expr = spelled(
            ty.clone(),
            local(0, ty.clone()),
            local(0, ty.clone()),
            lit(1, ty.clone()),
            lit(1, ty),
        );
        assert_eq!(
            refined(&expr, &ctx(), &Env::new(), Interval::top()),
            Interval::constant(0)
        );
    }

    /// A divisor of minus one leaves no remainder either, on the negative side of
    /// the magnitude rule.
    #[test]
    fn test_arith_binary_divisor_minus_one_leaves_no_remainder() {
        let ty = HirType::I32;
        let expr = spelled(
            ty.clone(),
            local(0, ty.clone()),
            local(0, ty.clone()),
            lit(-1, ty.clone()),
            lit(-1, ty),
        );
        assert_eq!(
            refined(&expr, &ctx(), &Env::new(), Interval::top()),
            Interval::constant(0)
        );
    }

    /// A divisor that is a local of unknown value still leaves a non-negative
    /// dividend's remainder in `[0, hi]`, whatever the divisor is.
    #[test]
    fn test_arith_binary_variable_divisor_keeps_a_nonneg_dividend_bound() {
        let ty = HirType::I32;
        let expr = spelled(
            ty.clone(),
            local(0, ty.clone()),
            local(0, ty.clone()),
            local(1, ty.clone()),
            local(1, ty),
        );
        assert_eq!(
            refined(&expr, &ctx(), &Env::new(), Interval::range(0, 5)),
            Interval::range(0, 5)
        );
    }

    /// `x - (x % 17) * 17` is not a remainder: its quotient is a modulus, and a
    /// modulus times its divisor is not the dividend.
    #[test]
    fn test_arith_binary_remainder_spelled_with_a_modulus_is_not_refined() {
        let ty = HirType::I32;
        let quotient = arith(
            ArithOp::Mod,
            ty.clone(),
            local(0, ty.clone()),
            lit(17, ty.clone()),
        );
        let product = arith(ArithOp::Mul, ty.clone(), quotient, lit(17, ty.clone()));
        let expr = arith(ArithOp::Sub, ty.clone(), local(0, ty.clone()), product);
        assert_eq!(
            refined(&expr, &ctx(), &Env::new(), Interval::top()),
            Interval::top()
        );
    }

    /// The divisor the quotient uses is local 1, bound to 17; the factor is local
    /// 2, which is not the same value, so the spelling is not a remainder. Read
    /// as a remainder by 17 it would be `[-16, 16]`.
    #[test]
    fn test_arith_binary_factor_from_another_local_is_not_the_divisor() {
        let ty = HirType::I32;
        let ctx = ctx();
        let mut env = Env::new();
        env_set(&mut env, &ctx, LocalId::new(1), Interval::constant(17));
        let expr = spelled(
            ty.clone(),
            local(0, ty.clone()),
            local(0, ty.clone()),
            local(1, ty.clone()),
            local(2, ty),
        );
        assert_eq!(refined(&expr, &ctx, &env, Interval::top()), Interval::top());
    }

    /// The same spelling over `f64` is not an integer remainder, so the integer
    /// rule does not read it.
    #[test]
    fn test_arith_binary_float_remainder_shape_is_not_refined() {
        let ty = HirType::F64;
        let expr = spelled(
            ty.clone(),
            local(0, ty.clone()),
            local(0, ty.clone()),
            lit(17, ty.clone()),
            lit(17, ty),
        );
        assert_eq!(
            refined(&expr, &ctx(), &Env::new(), Interval::top()),
            Interval::top()
        );
    }

    /// A zero divisor is the guard's business, and the value bound it leaves is
    /// the dividend's own: `[0, 1000]` survives, where a `rem_const(0)` would
    /// answer ⊤.
    #[test]
    fn test_arith_binary_zero_literal_divisor_keeps_the_dividend_bound() {
        let ty = HirType::I32;
        let expr = spelled(
            ty.clone(),
            local(0, ty.clone()),
            local(0, ty.clone()),
            lit(0, ty.clone()),
            lit(0, ty),
        );
        assert_eq!(
            refined(&expr, &ctx(), &Env::new(), Interval::range(0, 1000)),
            Interval::range(0, 1000)
        );
    }

    /// The divisor-first product with a divisor read from the environment: local 1
    /// is 17, so the remainder is read off it exactly as the literal form is.
    #[test]
    fn test_arith_binary_product_written_divisor_first_with_a_local_divisor() {
        let ty = HirType::I32;
        let ctx = ctx();
        let mut env = Env::new();
        env_set(&mut env, &ctx, LocalId::new(1), Interval::constant(17));
        let quotient = arith(
            ArithOp::Div,
            ty.clone(),
            local(0, ty.clone()),
            local(1, ty.clone()),
        );
        let product = arith(ArithOp::Mul, ty.clone(), local(1, ty.clone()), quotient);
        let expr = arith(ArithOp::Sub, ty.clone(), local(0, ty.clone()), product);
        assert_eq!(
            refined(&expr, &ctx, &env, Interval::top()),
            Interval::range(-16, 16)
        );
    }
}
