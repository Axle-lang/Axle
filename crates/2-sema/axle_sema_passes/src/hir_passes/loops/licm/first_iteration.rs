//! Whether a loop-body statement is certain to run first, so a trap it carries
//! may leave the loop without changing what the program does.
//!
//! LICM may move a trapping operation only to a point where it would have
//! executed anyway. Two facts make that so: the loop is entered at least once
//! ([`LoopEntry`]), and nothing observable precedes the operation in the body
//! ([`FirstIterationPrefix`]). The prefix is walked in statement order and
//! never looks across sibling branches, so a statement after a branch is judged
//! as if the branch had run. Both are conservative: when either is unknown the
//! trap stays in the loop, which costs a missed hoist and never a trap that
//! fires too early, too often or not at all.

use axle_hir::expr::HirExprKind;
use axle_hir::query::trip_count::const_trip_count;
use axle_hir::stmt::{HirForOfStmt, HirStmt, HirStmtKind};

use super::invariance::OverflowTraps;

/// Whether the loop's body is certain to run once.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum LoopEntry {
    /// The body runs before any test can skip it: a `do-while`, or a `for-of`
    /// over a range with literal bounds that holds a value.
    AlwaysRuns,
    /// A condition or a runtime bound may skip the body entirely.
    MaybeSkipped,
}

impl LoopEntry {
    /// The entry of a `for-of`: guaranteed only for a range both of whose
    /// bounds are literals and which holds at least one value. A runtime bound
    /// is unknown, never non-empty.
    pub(super) fn of_for_of(for_of: &HirForOfStmt) -> Self {
        let HirExprKind::RangeBinary(range) = &for_of.iterable.kind else {
            return LoopEntry::MaybeSkipped;
        };
        let holds_a_value =
            const_trip_count(&range.lo, &range.hi, range.inclusive).is_some_and(|count| count > 0);
        match holds_a_value {
            true => LoopEntry::AlwaysRuns,
            false => LoopEntry::MaybeSkipped,
        }
    }
}

/// Walks a body's top-level statements in order and answers, at each, whether
/// a trapping `let` standing there would run on the first iteration before any
/// other observable effect.
///
/// A statement left behind in the body ends the answer unless it has no effect
/// of its own: a statement that could trap, call, store or leave the body would
/// then run after the hoisted trap instead of before it.
pub(super) struct FirstIterationPrefix {
    effect_free_so_far: bool,
}

impl FirstIterationPrefix {
    /// The prefix at the top of a body entered as `entry` says.
    pub(super) fn at_entry(entry: LoopEntry) -> Self {
        FirstIterationPrefix {
            effect_free_so_far: entry == LoopEntry::AlwaysRuns,
        }
    }

    /// The overflow traps a statement at the current position may carry out of
    /// the loop.
    pub(super) fn overflow_traps(&self) -> OverflowTraps {
        match self.effect_free_so_far {
            true => OverflowTraps::Carried,
            false => OverflowTraps::Refused,
        }
    }

    /// Records a statement that stays in the body ahead of the next candidate.
    pub(super) fn passed_over(&mut self, stmt: &HirStmt) {
        let HirStmtKind::VariableDecl(decl) = &stmt.kind else {
            self.effect_free_so_far = false;
            return;
        };
        let initialiser_is_inert = decl
            .init
            .as_ref()
            .is_none_or(|init| init.can_be_discarded());
        self.effect_free_so_far &= initialiser_is_inert;
    }
}
