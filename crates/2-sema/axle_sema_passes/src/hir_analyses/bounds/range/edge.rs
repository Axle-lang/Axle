//! The environment an operand of a branching expression is evaluated in.
//!
//! `c ? a : b`, `a && b` and `a || b` run only some of their operands, and only
//! on one edge of a condition. Entry: the environment after the condition. Exit:
//! a copy narrowed by that edge, so a call or an index written in the operand
//! sees the guard that dominates it.

use axle_hir::expr::{HirExpr, HirLogicBinary};
use axle_hir_core::ops::LogicOp;

use crate::hir_analyses::range::env::{join_env, Env};
use crate::hir_analyses::range::eval::eval;
use crate::hir_analyses::range::narrow::{condition_is_write_free, narrow_false, narrow_true};
use crate::hir_analyses::range::{RangeCtx, RangeMode};

/// Which outcome of a condition an operand runs on.
#[derive(Clone, Copy)]
pub(super) enum Edge {
    /// The condition held.
    Taken,
    /// The condition did not hold.
    NotTaken,
}

/// `env` narrowed by `edge` of `cond`.
///
/// A condition that writes narrows nothing: its guard would describe a state the
/// write already moved.
pub(super) fn edge_env(ctx: &RangeCtx, env: &Env, cond: &HirExpr, edge: Edge) -> Env {
    let mut narrowed = env.clone();
    if condition_is_write_free(cond) {
        match edge {
            Edge::Taken => narrow_true(ctx, &mut narrowed, cond),
            Edge::NotTaken => narrow_false(ctx, &mut narrowed, cond),
        }
    }
    narrowed
}

/// Evaluate the operands of `&&` / `||`, the right one on the edge where it runs.
///
/// `a && b` runs `b` only when `a` held, and `a || b` only when it did not, so a
/// call written inside a guard chain (`x - n >= 0 && f(x - n)`) has its argument
/// proven by the conjuncts to its left. The environment after the pair is the
/// join of the path that stopped after the left operand and the one that ran both.
pub(super) fn eval_logic_operands(
    ctx: &RangeCtx,
    env: &mut Env,
    logic: &mut HirLogicBinary,
    mode: RangeMode,
) {
    eval(ctx, env, &mut logic.lhs, mode);
    let edge = match logic.op {
        LogicOp::And => Edge::Taken,
        LogicOp::Or => Edge::NotTaken,
    };
    let mut rhs_env = edge_env(ctx, env, &logic.lhs, edge);
    eval(ctx, &mut rhs_env, &mut logic.rhs, mode);
    *env = join_env(env, &rhs_env);
}
