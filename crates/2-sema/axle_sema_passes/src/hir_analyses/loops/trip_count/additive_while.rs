//! Trip bound for a `while` whose counter is stepped by a literal and tested
//! against a literal:
//!
//! ```text
//! var guard : i32 = 0;
//! while (guard < 6000) {
//!     guard = guard + 1;
//!     if (found) { break; }
//! }
//! ```
//!
//! Entry: the loop and the statements that precede it in its block. Exit: an
//! upper bound on how many times the body is entered, or
//! [`HirTripCount::Unknown`].
//!
//! # What is proven
//!
//! The counter holds `start + step * k` at the `k`-th test, because the loop
//! writes it nowhere but one top-level statement that runs on every iteration
//! that goes round again. The body is therefore entered at most
//! `ceil((limit - start) / step)` times for `<`, and `ceil((limit - start + 1) /
//! step)` for `<=`. A `break`, a `return` or a `throw` only shortens the loop, so
//! the bound stays an upper bound, never an exact count.
//!
//! # Which way it errs
//!
//! Each condition below can only be missed, never relaxed:
//!
//! - the counter is a local declared in the same block, initialised to a literal,
//!   with nothing written between its declaration and the loop;
//! - its address is never taken anywhere in the function, and no statement of
//!   the loop but the step writes it;
//! - the body has no `continue`, which would skip the step and let the counter
//!   stand still;
//! - the value after the last step stays inside the counter's type, so the count
//!   cannot wrap below the limit and run past the arithmetic.
//!
//! A loop that fails any of them keeps [`HirTripCount::Unknown`].

use std::collections::HashMap;
use std::num::NonZeroU32;

use axle_common::IntKind;
use axle_hir_core::ids::LocalId;
use axle_hir_core::ops::CmpOp;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::HirTripCount;

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind, HirWhileStmt};
use axle_hir::visitor::{walk_hir_stmt, HirVisit};

use axle_sema_facts::loops::counted::{step_delta, writes_in_block, writes_to};
use axle_sema_facts::place::addr_taken::AddressTaken;

/// What a function says about its locals, as the additive prover reads it.
pub(super) struct CounterFacts<'a> {
    /// The type of every local, where the counter's width comes from.
    pub(super) local_tys: &'a HashMap<LocalId, HirType>,
    /// The locals whose address the function hands out.
    pub(super) address_taken: &'a AddressTaken,
}

impl CounterFacts<'_> {
    /// The trip bound of `w`, given the statements that precede it in its block.
    pub(super) fn while_trip_count(&self, w: &HirWhileStmt, before: &[HirStmt]) -> HirTripCount {
        self.bound(w, before)
            .map_or(HirTripCount::Unknown, HirTripCount::AtMost)
    }

    fn bound(&self, w: &HirWhileStmt, before: &[HirStmt]) -> Option<NonZeroU32> {
        let header = Header::of(&w.condition)?;
        let counter_ty = self.local_tys.get(&header.counter)?;
        if *counter_ty != header.compare_ty || self.address_taken.locals.contains(&header.counter) {
            return None;
        }

        let kind = counter_ty.int_kind()?;
        let start = start_value(before, header.counter)?;
        let step = sole_step(&w.body, header.counter)?;
        let written_only_by_the_step =
            writes_in_block(header.counter, &w.body, &[&w.condition]) == 1;
        if !written_only_by_the_step || contains_continue(&w.body) {
            return None;
        }

        header.entries_at_most(kind, start, step)
    }
}

/// The exit test `counter < limit` / `counter <= limit` against a literal.
struct Header {
    counter: LocalId,
    limit: i128,
    inclusive: bool,
    /// The width the comparison is made in.
    compare_ty: HirType,
}

impl Header {
    fn of(condition: &HirExpr) -> Option<Self> {
        let HirExprKind::CmpBinary(cmp) = &condition.kind else {
            return None;
        };

        let inclusive = match cmp.op {
            CmpOp::Less => false,
            CmpOp::LessEq => true,
            CmpOp::Greater | CmpOp::GreaterEq | CmpOp::Eq | CmpOp::NotEq => return None,
        };

        let HirExprKind::Local(counter) = cmp.lhs.kind else {
            return None;
        };

        Some(Self {
            counter,
            limit: cmp.rhs.as_int_literal()?,
            inclusive,
            compare_ty: cmp.unified_ty.clone(),
        })
    }

    /// How many times the body can be entered by a counter that starts at
    /// `start` and rises by `step`, or `None` when the count cannot be bounded
    /// without a wrap.
    ///
    /// The last test that enters the body sees a value at most `limit` (`<=`) or
    /// `limit - 1` (`<`); the step after it must still fit the counter's type,
    /// or the counter would wrap below the limit and the arithmetic would not
    /// describe the loop.
    fn entries_at_most(&self, kind: IntKind, start: i128, step: i128) -> Option<NonZeroU32> {
        if !kind.contains(start) || !kind.contains(self.limit) {
            return None;
        }

        let last_entering = match self.inclusive {
            true => self.limit,
            false => self.limit.checked_sub(1)?,
        };

        if last_entering.checked_add(step)? > kind.max() {
            return None;
        }

        let span = self
            .limit
            .checked_sub(start)?
            .checked_add(i128::from(self.inclusive))?;
        let entries = match span > 0 {
            true => span.checked_add(step - 1)? / step,
            false => 0,
        };

        let entries = u32::try_from(entries).ok()?;

        // A loop that never enters its body still tests once, and `AtMost(1)`
        // is the smallest bound the enum spells.
        Some(NonZeroU32::new(entries).unwrap_or(NonZeroU32::MIN))
    }
}

/// The literal `counter` holds on entry: its declaration in `before`, with no
/// write to it between that declaration and the loop.
fn start_value(before: &[HirStmt], counter: LocalId) -> Option<i128> {
    let (position, declaration) = before.iter().enumerate().rev().find_map(|(at, stmt)| {
        let declaration = stmt.as_variable_decl()?;
        (declaration.local == counter).then_some((at, declaration))
    })?;

    if writes_to(counter, before.get(position + 1..)?, &[]) != 0 {
        return None;
    }
    declaration.init.as_ref()?.as_int_literal()
}

/// The literal `s >= 1` the body's one top-level step adds to `counter`, or
/// `None` when the body has no such step or more than one.
fn sole_step(body: &HirBlock, counter: LocalId) -> Option<i128> {
    let in_statements = body.stmts.iter().filter_map(|stmt| {
        let HirStmtKind::Expression(expr) = &stmt.kind else {
            return None;
        };
        step_delta(expr, counter)
    });
    let in_tail = body
        .result
        .as_deref()
        .and_then(|tail| step_delta(tail, counter));
    let mut steps = in_statements.chain(in_tail);
    let step = steps.next()?;
    let alone = steps.next().is_none();
    (alone && step >= 1).then_some(step)
}

/// Whether a `continue` appears anywhere in `body`. A `continue` of a nested
/// loop is counted too: refusing it only costs a bound.
fn contains_continue(body: &HirBlock) -> bool {
    let mut finder = ContinueFinder { found: false };
    finder.visit_block(body);
    finder.found
}

struct ContinueFinder {
    found: bool,
}

impl HirVisit for ContinueFinder {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if matches!(stmt.kind, HirStmtKind::Continue) {
            self.found = true;
            return;
        }
        walk_hir_stmt(self, stmt);
    }
}

#[cfg(test)]
mod tests;
