//! What the environment holds about a sum or difference of two bindings.
//!
//! A guard `x - n >= 0` is a fact about the value `x - n`, not about `x` or `n`
//! one at a time: when `n` is itself a range, narrowing `x` alone leaves the
//! difference at `[-3, 126]` and a call that passes `x - n` is no longer proven
//! non-negative. The environment therefore keeps one more entry for each such
//! expression, under a synthetic key, narrowed by the guard like a local and read
//! back wherever the same expression is evaluated.
//!
//! Entry: the function body, once the poison set and the rewritten parameters are
//! known. Exit: a table of the expressions a comparison names, each with its slot.
//!
//! # Why the entry cannot go stale
//!
//! A slot is true while neither operand changes. `env_set` is the one door a
//! local is written through, and it clears every slot that depends on the local,
//! so a store between the guard and the read drops the fact. A join keeps a slot
//! only if both edges hold it, and a poisoned local or a parameter the body
//! writes gets no slot at all: a store through an alias or a parameter write is
//! one the environment cannot follow.
//!
//! The held interval is the machine value of the expression, wrap included, since
//! that is the value the comparison tested. It is met with the arithmetic
//! transfer, never in place of it.

use std::collections::HashMap;

use axle_hir_core::ids::LocalId;
use axle_hir_core::ops::ArithOp;
use axle_interval::Interval;

use axle_hir::expr::{HirArithBinary, HirExpr, HirExprKind};
use axle_hir::stmt::HirBlock;
use axle_hir::visitor::{walk_hir_expr, HirVisit};

use super::env::{Env, EXPRESSION_SLOT_BASE};
use super::narrow;
use super::RangeCtx;

/// The identity of a tracked expression: its operands' environment keys and its
/// operator. A sum's operands are ordered, so `a + b` and `b + a` are one entry.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct ExpressionKey {
    first: LocalId,
    second: LocalId,
    op: ArithOp,
}

/// The expressions of one function the environment tracks, and which slot holds
/// each.
#[derive(Default)]
pub(super) struct ExpressionFacts {
    slots: HashMap<ExpressionKey, LocalId>,
    dependents: HashMap<LocalId, Vec<LocalId>>,
}

impl ExpressionFacts {
    /// Every sum or difference of two bindings that a comparison in `body` names.
    pub(super) fn collect(ctx: &RangeCtx, body: &HirBlock) -> Self {
        let mut collector = Collector {
            ctx,
            facts: Self::default(),
        };
        collector.visit_block(body);
        collector.facts
    }

    /// The slot that holds `arith`, when it is a tracked expression.
    pub(super) fn slot_of(&self, ctx: &RangeCtx, arith: &HirArithBinary) -> Option<LocalId> {
        Self::key_of(ctx, arith).and_then(|key| self.slots.get(&key).copied())
    }

    /// The interval the environment holds for `arith`, ⊤ when it holds none.
    pub(super) fn held(&self, ctx: &RangeCtx, env: &Env, arith: &HirArithBinary) -> Interval {
        match self.slot_of(ctx, arith) {
            Some(slot) => env.get(&slot),
            None => Interval::top(),
        }
    }

    /// The slots a write to `id` makes stale.
    pub(super) fn dependents_of(&self, id: LocalId) -> &[LocalId] {
        self.dependents.get(&id).map_or(&[], Vec::as_slice)
    }

    fn key_of(ctx: &RangeCtx, arith: &HirArithBinary) -> Option<ExpressionKey> {
        if !matches!(arith.op, ArithOp::Add | ArithOp::Sub) || !arith.unified_ty.is_integer() {
            return None;
        }
        // Both operands are read at the expression's own width, or the key would
        // name two different machine values.
        if arith.lhs.ty != arith.unified_ty || arith.rhs.ty != arith.unified_ty {
            return None;
        }
        let lhs = Self::binding(ctx, &arith.lhs)?;
        let rhs = Self::binding(ctx, &arith.rhs)?;
        let (first, second) = match arith.op {
            ArithOp::Add if rhs < lhs => (rhs, lhs),
            _ => (lhs, rhs),
        };
        Some(ExpressionKey {
            first,
            second,
            op: arith.op,
        })
    }

    /// The environment key of an operand a store can be followed through.
    fn binding(ctx: &RangeCtx, operand: &HirExpr) -> Option<LocalId> {
        let slot = narrow::narrowable_slot(ctx, operand)?;
        match ctx.is_poisoned(slot) {
            true => None,
            false => Some(slot),
        }
    }

    fn register(&mut self, ctx: &RangeCtx, arith: &HirArithBinary) {
        let Some(key) = Self::key_of(ctx, arith) else {
            return;
        };
        if self.slots.contains_key(&key) {
            return;
        }
        let Some(slot) = u32::try_from(self.slots.len())
            .ok()
            .and_then(|index| EXPRESSION_SLOT_BASE.checked_add(index))
            .map(LocalId::new)
        else {
            return;
        };
        self.slots.insert(key, slot);
        self.dependents.entry(key.first).or_default().push(slot);
        if key.second != key.first {
            self.dependents.entry(key.second).or_default().push(slot);
        }
    }
}

struct Collector<'a> {
    ctx: &'a RangeCtx,
    facts: ExpressionFacts,
}

impl HirVisit for Collector<'_> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::CmpBinary(compare) = &expr.kind {
            for side in [&compare.lhs, &compare.rhs] {
                if let HirExprKind::ArithBinary(arith) = &side.kind {
                    self.facts.register(self.ctx, arith);
                }
            }
        }
        walk_hir_expr(self, expr);
    }
}
