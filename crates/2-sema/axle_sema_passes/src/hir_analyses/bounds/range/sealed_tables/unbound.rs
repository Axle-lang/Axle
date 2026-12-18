//! Evaluating one expression with every local unknown.
//!
//! The one place the table analysis meets the ordinary expression evaluator:
//! initializers and stored values both ride it, so a value that depends on a
//! local contributes the whole window of its type — wider, never narrower, than
//! the truth, at whichever point the store runs.

use axle_interval::Interval;

use axle_hir::expr::HirExpr;

use crate::hir_analyses::range::env::Env;
use crate::hir_analyses::range::eval_pure::eval_pure;
use crate::hir_analyses::range::RangeCtx;

/// The interval of `value` under an environment that tracks no local.
///
/// The read-only evaluator, which stamps nothing and threads no write: the
/// masks and casts a stored value is made of ride its transfer table, and a
/// shape it cannot answer reads as ⊤ rather than borrowing a `&mut` tree.
pub(super) fn interval_unbound(ctx: &RangeCtx, value: &HirExpr) -> Interval {
    eval_pure(ctx, &Env::new(), value)
}

/// The interval of `value` under `env`, which holds the loop counters the store
/// sits inside. Anything else stays unknown, as in [`interval_unbound`].
pub(super) fn interval_under(ctx: &RangeCtx, env: &Env, value: &HirExpr) -> Interval {
    eval_pure(ctx, env, value)
}
