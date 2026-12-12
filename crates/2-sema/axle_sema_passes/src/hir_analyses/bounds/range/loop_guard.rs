//! The operand intervals of a `while` guard, read off the abstract state at the
//! point the guard is tested.
//!
//! Role: `interp` reads the guard's operands twice per `while` — against the
//! state the loop is entered with ([`entry_operands`]), and against the
//! converged loop head that covers every test ([`file`]) — and files the pair
//! through [`super::RangeCtx::mark_loop_guard`]. Whether a guard bounds a trip
//! count is `hir_analyses::short_trip`'s question, so nothing here names a
//! counter or a step.
//!
//! Entry invariant: `env` is a state at which the guard is about to be evaluated.
//! Exit invariant: `None` unless the guard is a pure integer comparison; nothing
//! is recorded and the environment is untouched either way.

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::{GuardOperands, HirLoopGuardRanges};

use super::env::Env;
use super::eval::eval;
use super::narrow::condition_is_write_free;
use super::{RangeCtx, RangeMode};

/// [`operands`] on the stamping round, and `None` on the rounds that only
/// search for the fixpoint: only the converged round files anything.
pub(super) fn entry_operands(
    ctx: &RangeCtx,
    env: &Env,
    guard: &mut HirExpr,
    mode: RangeMode,
) -> Option<GuardOperands> {
    if mode.stamps() {
        operands(ctx, env, guard)
    } else {
        None
    }
}

/// File what the guard compares, given its operands at loop entry (`first_test`)
/// and `env`, the state covering every test. Nothing is filed on a search round,
/// or when either reading is unavailable.
pub(super) fn file(
    ctx: &RangeCtx,
    first_test: Option<GuardOperands>,
    env: &Env,
    guard: &mut HirExpr,
    mode: RangeMode,
) {
    if !mode.stamps() {
        return;
    }
    let (Some(first_test), Some(every_test)) = (first_test, operands(ctx, env, guard)) else {
        return;
    };
    ctx.mark_loop_guard(
        guard.id,
        HirLoopGuardRanges {
            first_test,
            every_test,
        },
    );
}

/// The intervals of `guard`'s two sides under `env`, or `None` when `guard` is
/// not a comparison of integers whose evaluation stores nothing.
///
/// A guard that writes (`i++ < n`) tests the second operand against a state its
/// first operand already changed, so one reading of the pair would be two
/// different program points.
fn operands(ctx: &RangeCtx, env: &Env, guard: &mut HirExpr) -> Option<GuardOperands> {
    if !condition_is_write_free(guard) {
        return None;
    }
    let HirExprKind::CmpBinary(comparison) = &mut guard.kind else {
        return None;
    };
    if !comparison.unified_ty.is_integer() {
        return None;
    }
    // Each side reads a scratch copy with `RangeMode::Measure`: a dry reading
    // records nothing and cannot move the state the real evaluation threads.
    let lhs = eval(
        ctx,
        &mut env.clone(),
        &mut comparison.lhs,
        RangeMode::Measure,
    );
    let rhs = eval(
        ctx,
        &mut env.clone(),
        &mut comparison.rhs,
        RangeMode::Measure,
    );
    Some(GuardOperands { lhs, rhs })
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, LocalId, ParamId};
    use axle_hir_core::ops::CmpOp;
    use axle_hir_core::ty::{HirType, ScalarSignedness};
    use axle_interval::Interval;

    use axle_hir::expr::HirCmpBinary;

    use super::*;
    use crate::hir_analyses::range::env::env_set;

    fn expr(ty: HirType, kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(1), Span::dummy(), ty, kind)
    }

    fn comparison(op: CmpOp, lhs: HirExpr, rhs: HirExpr, unified_ty: HirType) -> HirExpr {
        expr(
            HirType::Bool,
            HirExprKind::CmpBinary(HirCmpBinary {
                op,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
                unified_ty,
                signedness: ScalarSignedness::Signed,
            }),
        )
    }

    fn local(id: u32) -> HirExpr {
        expr(HirType::I32, HirExprKind::Local(LocalId::new(id)))
    }

    #[test]
    fn test_file_records_the_entry_and_every_test_readings_of_a_guard() {
        let ctx = RangeCtx::for_test(Default::default());
        let mut env = Env::new();
        env_set(&mut env, &ctx, LocalId::new(0), Interval::constant(2));
        env_set(&mut env, &ctx, LocalId::new(1), Interval::range(0, 9));
        let mut guard = comparison(CmpOp::LessEq, local(0), local(1), HirType::I32);
        let first = entry_operands(&ctx, &env, &mut guard, RangeMode::Stamp);
        file(&ctx, first, &env, &mut guard, RangeMode::Stamp);
        let filed = ctx.loop_guards.borrow();
        let ranges = filed.get(&guard.id).expect("a stamped guard is filed");
        assert_eq!(ranges.first_test.rhs, Interval::range(0, 9));
        assert_eq!(ranges.every_test.lhs, Interval::constant(2));
    }

    #[test]
    fn test_file_records_nothing_on_a_search_round() {
        let ctx = RangeCtx::for_test(Default::default());
        let env = Env::new();
        let mut guard = comparison(CmpOp::LessEq, local(0), local(1), HirType::I32);
        let first = entry_operands(&ctx, &env, &mut guard, RangeMode::Measure);
        assert_eq!(first, None);
        file(&ctx, first, &env, &mut guard, RangeMode::Measure);
        assert!(ctx.loop_guards.borrow().is_empty());
    }

    #[test]
    fn test_operands_integer_comparison_reads_both_sides_under_the_state() {
        let ctx = RangeCtx::for_test(Default::default());
        let mut env = Env::new();
        env_set(&mut env, &ctx, LocalId::new(0), Interval::constant(2));
        env_set(&mut env, &ctx, LocalId::new(1), Interval::range(0, 9));
        let mut guard = comparison(CmpOp::LessEq, local(0), local(1), HirType::I32);
        assert_eq!(
            operands(&ctx, &env, &mut guard),
            Some(GuardOperands {
                lhs: Interval::constant(2),
                rhs: Interval::range(0, 9),
            })
        );
    }

    #[test]
    fn test_operands_unknown_side_reads_top_not_a_guess() {
        let ctx = RangeCtx::for_test(Default::default());
        let param = expr(HirType::I32, HirExprKind::Param(ParamId::new(0)));
        let mut guard = comparison(CmpOp::LessEq, local(0), param, HirType::I32);
        let read = operands(&ctx, &Env::new(), &mut guard).expect("an integer comparison");
        assert_eq!(read.rhs, Interval::top());
    }

    #[test]
    fn test_operands_float_comparison_is_not_read() {
        let ctx = RangeCtx::for_test(Default::default());
        let mut guard = comparison(CmpOp::Less, local(0), local(1), HirType::F64);
        assert_eq!(operands(&ctx, &Env::new(), &mut guard), None);
    }

    #[test]
    fn test_operands_non_comparison_guard_is_not_read() {
        let ctx = RangeCtx::for_test(Default::default());
        let mut guard = expr(HirType::Bool, HirExprKind::BoolLiteral(true));
        assert_eq!(operands(&ctx, &Env::new(), &mut guard), None);
    }
}
