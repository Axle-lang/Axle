//! Read-only interval evaluator for the value-range analysis.
//!
//! Where [`super::eval::eval`] threads the environment through embedded writes
//! and stamps index sites, `eval_pure` just reads the abstract value of a
//! simple sub-expression — the `for-of` range bounds and the right-hand side of
//! a loop guard, where no store is expected. Best-effort and **conservative**:
//! any shape it does not model yields ⊤ (a wider bound), and its saturating
//! arithmetic only ever over-approximates the concrete value, so a bound it
//! returns is never tighter than reality — the property that keeps the
//! induction seed and the guard narrowing sound.

use crate::hir_analyses::range::env::{env_get, Env};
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
            match b.op {
                ArithOp::Add => l.add(r),
                ArithOp::Sub => l.sub(r),
                ArithOp::Mul => l.mul(r),
                ArithOp::Mod => match b.rhs.as_int_literal() {
                    Some(c) => l.rem_const(c as i128),
                    None => Interval::top(),
                },
                ArithOp::Div => Interval::top(),
            }
        }
        HirExprKind::Cast(c) if matches!(c.kind, CastKind::IntWidening) => {
            eval_pure(ctx, env, &c.expr)
        }
        _ => Interval::top(),
    }
}
