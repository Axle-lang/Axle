//! A comparison operand that is a local plus or minus an offset.
//!
//! `x - n >= 0` says something about `x` as soon as `n` is bounded: `x` is at
//! least the other side plus `n`. [`ShiftedOperand`] reads that shape and moves
//! the other side across the offset, so `narrow_slot` can apply the ordinary
//! `Local <cmp> bound` rule to the local.
//!
//! Entry: a comparison operand and the environment past the condition. Exit: the
//! local to narrow and the bound to narrow it by, or nothing.
//!
//! # Why the exactness test
//!
//! Axle integers wrap, so `x - n >= 0` over the machine value says nothing about
//! `x` when the subtraction can wrap: `i32::MIN - 1` is `i32::MAX`, which passes
//! the guard. The shift is taken only when the held intervals prove the
//! operation's exact result stays inside its type, so the machine comparison and
//! the mathematical one agree. A guard that cannot be shown wrap-free narrows
//! nothing, which keeps a wider, still-valid interval.

use axle_hir_core::ids::LocalId;
use axle_hir_core::ops::ArithOp;
use axle_interval::Interval;

use axle_hir::expr::{HirExpr, HirExprKind};

use axle_sema_facts::int::ty_range;

use super::env::{self, Env};
use super::eval_pure::eval_pure;
use super::narrow;
use super::RangeCtx;

/// Which way the offset moves the local.
#[derive(Clone, Copy)]
enum Shift {
    Added,
    Subtracted,
}

/// A local read through `local + offset` or `local - offset`, proven not to wrap.
pub(super) struct ShiftedOperand {
    /// The local the guard narrows.
    pub(super) slot: LocalId,
    offset: Interval,
    shift: Shift,
}

impl ShiftedOperand {
    /// The shifted local `side` reads, when its offset is bounded and the
    /// operation cannot wrap over the intervals the environment holds.
    pub(super) fn of(ctx: &RangeCtx, env: &Env, side: &HirExpr) -> Option<Self> {
        let HirExprKind::ArithBinary(arith) = &side.kind else {
            return None;
        };
        let window = ty_range::int_type_range(&side.ty)?;

        let (slot, other, shift) = match (
            arith.op,
            narrow::narrowable_slot(ctx, &arith.lhs),
            narrow::narrowable_slot(ctx, &arith.rhs),
        ) {
            (ArithOp::Add, Some(slot), _) => (slot, &arith.rhs, Shift::Added),
            (ArithOp::Add, None, Some(slot)) => (slot, &arith.lhs, Shift::Added),
            (ArithOp::Sub, Some(slot), _) => (slot, &arith.rhs, Shift::Subtracted),
            _ => return None,
        };

        let offset = eval_pure(ctx, env, other);
        let held = match ctx.local_range(slot) {
            Some(held_window) => env::env_get(env, ctx, slot).meet(held_window),
            None => env::env_get(env, ctx, slot),
        };
        let exact = match shift {
            Shift::Added => held.add(offset),
            Shift::Subtracted => held.sub(offset),
        };
        match exact.le(window) {
            true => Some(Self {
                slot,
                offset,
                shift,
            }),
            false => None,
        }
    }

    /// `bound` moved across the offset: the interval the local itself is
    /// compared with once the shift is undone.
    pub(super) fn unshifted(&self, bound: Interval) -> Interval {
        match self.shift {
            Shift::Added => bound.sub(self.offset),
            Shift::Subtracted => bound.add(self.offset),
        }
    }
}
