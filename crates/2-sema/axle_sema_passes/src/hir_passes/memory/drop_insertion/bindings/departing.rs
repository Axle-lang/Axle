//! A fresh binding that leaves later in its block is the frame's until it does.
//!
//! `let t = new Leaf(x); risky(); return t;` hands `t` to the caller, and
//! `h.a = t` hands it to `h`. Read for the whole body, either departure leaves
//! the frame owing no release at all, which is right after the departure and
//! wrong before it: a raise in `risky()` abandons a value nobody else has seen,
//! and so does an early `return` above the departure.
//!
//! This module gives such a binding its scope-exit release back and takes it off
//! again just before the first statement of its block that could hand it on.
//! Every exit before that statement, a raise or a `return`, releases the value;
//! every exit at or after it leaves the value to whoever took it, as before.
//!
//! An `own` parameter is the frame's until it leaves for the same reason. It is
//! bound to an entry local (`bindings::own_param_binding`), read here like any
//! other.
//!
//! # Which bindings
//!
//! A `let` written as a statement of a block, whose initialiser delivers storage
//! the body solely owns (a bare allocation, a call whose callee hands its
//! result over, or the `own` parameter an entry local stands for), that today
//! has no release (moved out somewhere in the body, or
//! bound to an allocation the escape analysis says escapes), and that a later
//! statement of the same block may hand on. That last clause is what lets the
//! escape verdict stand where this walk sees no departure: the value may have
//! left through something the walk does not read, and is left to its holder.
//!
//! Left out, keeping the body-wide answer: an allocation whose constructor
//! parks its receiver (it left at its declaration), a name a drop flag serves
//! (the flag already says which path moved it), one dropped by hand and one
//! stored into again.
//!
//! A task's body is read like any other. Its bindings become fields of the task's
//! frame, whose teardown leaves a field the body also hands on alone
//! (`machine_lowering::frame::release_nulling`): the releases filed here are then
//! the only ones that value has.
//!
//! Which statement it leaves by is [`BeyondUse`]'s answer.
//!
//! Entry: the untouched body. Exit: the candidates, and a watch the walk
//! consults before each statement of each block.

use std::collections::HashSet;

use axle_hir_core::ids::LocalId;
use axle_hir_core::verdict::{AllocEscape, LocalRole};

use axle_hir::expr::{HirExpr, StorageOrigin};
use axle_hir::program::HirFunction;
use axle_hir::query::Probe;
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_block, HirVisit};

use axle_sema_facts::cfg::unwind;
use axle_sema_facts::ownership::retention::OwnershipFacts;

use super::beyond_use::{BareReturn, BeyondUse};
use super::drop_flags::DropFlags;
use super::hand_release::DroppedLocals;
use crate::hir_passes::memory::drop_insertion::ledger::release::Withheld;
use crate::hir_passes::memory::drop_insertion::program::callee_returns::CalleeReturns;
use crate::hir_passes::memory::drop_insertion::walk::walker::Walker;

/// What decides which bindings are candidates.
#[derive(Clone, Copy)]
pub(in super::super) struct DepartingInputs<'a> {
    /// The locals the body moves out somewhere.
    pub(in super::super) moved_out: &'a HashSet<LocalId>,
    /// The locals stored into after their declaration.
    pub(in super::super) rebound: &'a HashSet<LocalId>,
    /// The drop flags planned for the body.
    pub(in super::super) flags: &'a DropFlags,
    /// The locals a `drop` names.
    pub(in super::super) dropped: &'a DroppedLocals,
    /// Whether a call hands its result over.
    pub(in super::super) results: CalleeReturns<'a>,
    /// What callees and constructors keep of their arguments and receivers.
    pub(in super::super) facts: &'a OwnershipFacts,
}

/// The bindings of one body that are the frame's until they leave.
#[derive(Debug, Default)]
pub(in super::super) struct DepartingLocals {
    candidates: HashSet<LocalId>,
}

impl DepartingLocals {
    /// The candidates of `f`.
    pub(in super::super) fn of(f: &HirFunction, inputs: DepartingInputs<'_>) -> Self {
        let mut scan = CandidateScan {
            inputs,
            transferred: f.locals_in_role(LocalRole::TransferredParam),
            candidates: HashSet::new(),
        };
        scan.visit_block(&f.body);
        Self {
            candidates: scan.candidates,
        }
    }

    /// `true` when `local` is a candidate.
    pub(in super::super) fn contains(&self, local: LocalId) -> bool {
        self.candidates.contains(&local)
    }

    /// `withheld` without the body-wide move-out of the candidates: each is
    /// released until it leaves, and the walk withholds it again at the
    /// statement it leaves through.
    pub(in super::super) fn without_departing_moves(
        &self,
        withheld: Vec<(LocalId, Withheld)>,
    ) -> Vec<(LocalId, Withheld)> {
        withheld
            .into_iter()
            .filter(|(local, reason)| {
                !(self.contains(*local) && matches!(reason, Withheld::MovedOut))
            })
            .collect()
    }
}

/// The walk that finds the candidates: a `let` that is a statement of a block.
struct CandidateScan<'a> {
    inputs: DepartingInputs<'a>,
    /// The entry locals of the `own` parameters bound before the plan.
    transferred: HashSet<LocalId>,
    candidates: HashSet<LocalId>,
}

impl CandidateScan<'_> {
    /// Note the declaration at `index` of `block` when it is a candidate.
    fn note(&mut self, block: &HirBlock, index: usize) {
        let HirStmtKind::VariableDecl(decl) = &block.stmts[index].kind else {
            return;
        };
        let Some(init) = decl.init.as_ref() else {
            return;
        };
        let local = decl.local;
        let inputs = self.inputs;
        let leaves = match init.peel_casts().storage_origin() {
            StorageOrigin::Object(alloc) => match inputs.facts.allocation_may_park_receiver(init) {
                true => false,
                false => match alloc.escape {
                    AllocEscape::Escapes => true,
                    AllocEscape::Confined
                    | AllocEscape::OutlivesItsSlot
                    | AllocEscape::SharesAHeapSlot => inputs.moved_out.contains(&local),
                    AllocEscape::Unproven | AllocEscape::EscapesToJoinedTasks => false,
                },
            },
            // An array carries no escape verdict to tell a departure from a
            // frame-resident buffer, so it keeps the body-wide answer.
            StorageOrigin::ZeroedBuffer => false,
            StorageOrigin::ParamRead(_) => self.transferred.contains(&local),
            StorageOrigin::FrameObject
            | StorageOrigin::SharedObject
            | StorageOrigin::ShareOfOwned
            | StorageOrigin::Environment
            | StorageOrigin::ArrayLiteral(_)
            | StorageOrigin::ArrayRepeat
            | StorageOrigin::ArrayConcat
            | StorageOrigin::StringConcat
            | StorageOrigin::Call(_)
            | StorageOrigin::Awaited
            | StorageOrigin::Launch
            | StorageOrigin::ThreadHandle
            | StorageOrigin::StructLiteral(_)
            | StorageOrigin::EnumLiteral(_)
            | StorageOrigin::TupleLiteral
            | StorageOrigin::Block(_)
            | StorageOrigin::Branch
            | StorageOrigin::Cast
            | StorageOrigin::Null
            | StorageOrigin::StringLiteral
            | StorageOrigin::LocalRead(_)
            | StorageOrigin::Projection
            | StorageOrigin::Unshared
            | StorageOrigin::WeakShare
            | StorageOrigin::OtherRead
            | StorageOrigin::NoStorage => {
                inputs.moved_out.contains(&local) && inputs.results.is_freed_by_its_name(init)
            }
        };
        let kept_by_name = inputs.flags.is_candidate(local)
            || inputs.dropped.contains(local)
            || inputs.rebound.contains(&local);
        if leaves && !kept_by_name && self.leaves_later(block, index, local) {
            self.candidates.insert(local);
        }
    }

    /// `true` when a statement after `index`, or the tail, may hand `local` on.
    fn leaves_later(&self, block: &HirBlock, index: usize, local: LocalId) -> bool {
        let facts = self.inputs.facts;
        let in_stmts = block.stmts[index + 1..]
            .iter()
            .any(|stmt| BeyondUse::new(local, facts, BareReturn::Leaves).in_stmt(stmt));
        in_stmts
            || block
                .result
                .as_ref()
                .is_some_and(|tail| BeyondUse::new(local, facts, BareReturn::Leaves).in_expr(tail))
    }
}

/// `true` when `local`, declared at the top of `body`, may be handed on by a
/// statement of that block, and some exit of the body goes without it: one
/// ahead of that statement, or one past it when the statement hands the value on
/// by a `return` it holds under a condition.
///
/// A raise is such an exit, and the statement the value leaves by counts: one of
/// its operands may raise before the value is taken (`unwind::still_owned`).
pub(in super::super) fn an_exit_goes_without(
    body: &HirBlock,
    local: LocalId,
    facts: &OwnershipFacts,
) -> bool {
    let mut an_exit_is_behind = false;
    for stmt in &body.stmts {
        an_exit_is_behind |=
            stmt.any_expr(|node| Probe::found_when(unwind::carries_unwind_edge(node)));
        if BeyondUse::new(local, facts, BareReturn::Leaves).in_stmt(stmt) {
            return an_exit_is_behind || leaves_by_a_return_within(stmt, local, facts);
        }
        an_exit_is_behind |= stmt.can_leave_the_function();
    }
    body.result.as_ref().is_some_and(|tail| {
        let leaves = BeyondUse::new(local, facts, BareReturn::Leaves).in_expr(tail);
        leaves && (an_exit_is_behind || unwind::subtree_unwinds(tail))
    })
}

/// `true` when `stmt`, which may hand `local` on, does so only by a `return` it
/// holds: a path that misses that `return` still has the value.
fn leaves_by_a_return_within(stmt: &HirStmt, local: LocalId, facts: &OwnershipFacts) -> bool {
    let is_the_return = matches!(stmt.kind, HirStmtKind::Return(_));
    !is_the_return && !BeyondUse::new(local, facts, BareReturn::SparedByItsExit).in_stmt(stmt)
}

impl HirVisit for CandidateScan<'_> {
    fn visit_block(&mut self, block: &HirBlock) {
        for index in 0..block.stmts.len() {
            self.note(block, index);
        }
        walk_hir_block(self, block);
    }
}

/// The candidates declared in each block the walk is inside, innermost last.
#[derive(Debug, Default, Clone)]
pub(in super::super) struct DepartureWatch {
    blocks: Vec<Vec<LocalId>>,
}

impl DepartureWatch {
    /// A block opens.
    pub(in super::super) fn enter_block(&mut self) {
        self.blocks.push(Vec::new());
    }

    /// The innermost block closes; what it watched leaves with its frame.
    pub(in super::super) fn leave_block(&mut self) {
        self.blocks.pop();
    }

    /// Watch `local`, just declared in the innermost block.
    pub(in super::super) fn watch(&mut self, local: LocalId) {
        if let Some(block) = self.blocks.last_mut() {
            block.push(local);
        }
    }

    /// The watched bindings of the innermost block that `stmt` may hand on,
    /// withdrawn from the watch: the caller takes their release off before
    /// walking it.
    pub(in super::super) fn leaving_in_stmt(
        &mut self,
        stmt: &HirStmt,
        facts: &OwnershipFacts,
    ) -> Vec<LocalId> {
        self.take_leaving(|local| {
            BeyondUse::new(local, facts, BareReturn::SparedByItsExit).in_stmt(stmt)
        })
    }

    /// [`Self::leaving_in_stmt`] for a block's tail expression.
    pub(in super::super) fn leaving_in_expr(
        &mut self,
        expr: &HirExpr,
        facts: &OwnershipFacts,
    ) -> Vec<LocalId> {
        self.take_leaving(|local| {
            BeyondUse::new(local, facts, BareReturn::SparedByItsExit).in_expr(expr)
        })
    }

    fn take_leaving(&mut self, mut leaves: impl FnMut(LocalId) -> bool) -> Vec<LocalId> {
        let Some(block) = self.blocks.last_mut() else {
            return Vec::new();
        };
        let (leaving, staying): (Vec<LocalId>, Vec<LocalId>) =
            block.iter().copied().partition(|local| leaves(*local));
        *block = staying;
        leaving
    }
}

impl Walker<'_> {
    /// Before `stmt` is walked: take off the release of every watched binding
    /// of this block the statement may hand on, so no exit at or after it
    /// releases a value somebody else now holds. A site of `stmt` that raises before
    /// the value is taken is told apart first (`unwind::still_owned`).
    pub(in super::super) fn release_leaving_bindings_before(&mut self, stmt: &HirStmt) {
        let facts = self.tables.exit_retention.facts;
        let leaving = self.departure_watch.leaving_in_stmt(stmt, facts);
        self.note_still_owned_in_stmt(stmt, &leaving);
        self.withdraw_departed(leaving);
    }

    /// [`Self::release_leaving_bindings_before`] for a block's tail.
    pub(in super::super) fn release_leaving_bindings_before_tail(&mut self, tail: &HirExpr) {
        let facts = self.tables.exit_retention.facts;
        let leaving = self.departure_watch.leaving_in_expr(tail, facts);
        self.note_still_owned_in_tail(tail, &leaving);
        self.withdraw_departed(leaving);
    }

    fn withdraw_departed(&mut self, leaving: Vec<LocalId>) {
        for local in leaving {
            self.withdraw_release(local, Withheld::MovedOut);
        }
    }

    /// After `stmt` is walked: watch the binding it declared when it is a
    /// candidate, its release now filed in this block.
    pub(in super::super) fn watch_departing_binding(&mut self, declared: Option<LocalId>) {
        if let Some(local) = declared.filter(|local| self.departing.contains(*local)) {
            self.departure_watch.watch(local);
        }
    }
}

#[cfg(test)]
mod bare_return_tests {
    use axle_hir::stmt::HirStmtKind;

    use crate::tests;
    use crate::tests::user_fn;

    /// How many releases of an object end the body of `scenario`, whose first
    /// parameter picks the path.
    fn releases_past_the_branch(body: &str) -> usize {
        let source = format!(
            "class Node {{ pub v : i32; Node(v : i32) {{ self.v = v; }} drop() {{}} }}
class Kept {{ pub node : Node; Kept(own node : Node) {{ self.node = node; }} }}
fn scenario(c : i32) : Node {{ {body} }}
"
        );
        let program = tests::analyze_code(&source).expect("the fixture analyses");
        user_fn(&program, "scenario")
            .body
            .stmts
            .iter()
            .filter(|stmt| matches!(stmt.kind, HirStmtKind::DropOwnedObject { .. }))
            .count()
    }

    #[test]
    fn test_departing_a_bare_return_in_a_branch_leaves_the_release_to_the_other_path() {
        let body = "let a = new Node(1); if (c == 1) { return a; } return new Node(2);";
        assert_eq!(releases_past_the_branch(body), 1);
    }

    #[test]
    fn test_departing_each_of_two_names_is_released_where_the_other_is_returned() {
        let body = "let a = new Node(1); let b = new Node(2);
if (c == 1) { return a; } return b;";
        assert_eq!(releases_past_the_branch(body), 1);
    }

    /// The object went into another value, which the exit does not spare.
    #[test]
    fn test_departing_a_store_in_a_branch_still_takes_the_release_away() {
        let body = "let a = new Node(1);
if (c == 1) { let kept = new Kept(own a); return new Node(kept.node.v); } return new Node(2);";
        assert_eq!(releases_past_the_branch(body), 0);
    }
}
