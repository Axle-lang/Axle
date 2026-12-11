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
//! # Which bindings
//!
//! A `let` written as a statement of a block, whose initialiser delivers storage
//! the body solely owns (a bare allocation, or a call whose callee hands its
//! result over), that today has no release (moved out somewhere in the body, or
//! bound to an allocation the escape analysis says escapes), and that a later
//! statement of the same block may hand on. That last clause is what lets the
//! escape verdict stand where this walk sees no departure: the value may have
//! left through something the walk does not read, and is left to its holder.
//!
//! Left out, keeping the body-wide answer: an allocation whose constructor
//! parks its receiver (it left at its declaration), a name a drop flag serves
//! (the flag already says which path moved it), one dropped by hand, one stored
//! into again, and any binding of an `async` body, whose raising paths resume a
//! coroutine frame this walk does not model.
//!
//! # Where it leaves
//!
//! A statement mentions the binding *beyond a use* unless every appearance is
//! one of: a read of a field or an element whose value names no storage, a
//! store into one of its fields, or an argument the callee only lends
//! ([`OwnershipFacts::lends_arg`]). Anything else is a statement the value may
//! leave through: a field read that yields a pointer (`return t.child` must not
//! release `t` under the child it returns), and any launch, closure or
//! coroutine in the statement, whose body may name the binding after the
//! statement ends — the call inside `spawn f(t)` lends `t` to nobody.
//!
//! An `async` call never lends here, and for an object that agrees with the
//! release side's door
//! ([`CallMoves::argument_holders`](super::call_moves::CallMoves::argument_holders)):
//! the door strikes the coroutine frame of an object only when the awaited
//! value may name it, and a value that may name it is not a loan either. Asked
//! of the call's own `Future` type, which names no storage, the door would read
//! a loan where the awaiter holds a view.
//!
//! Entry: the untouched body. Exit: the candidates, and a watch the walk
//! consults before each statement of each block.

use std::collections::HashSet;

use axle_hir_core::ids::LocalId;
use axle_hir_core::verdict::AllocEscape;

use axle_hir::expr::{HirCallTarget, HirExpr, HirExprKind, HirLValue};
use axle_hir::program::HirFunction;
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_block, walk_hir_expr, walk_hir_stmt, HirVisit};

use axle_sema_facts::ownership::retention::OwnershipFacts;

use super::drop_flags::DropFlags;
use super::fresh_storage::{AllocationKind, FreshStorage};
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
        if f.is_async {
            return Self::default();
        }
        let mut scan = CandidateScan {
            inputs,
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
        let leaves = match FreshStorage::of(init, inputs.results) {
            FreshStorage::Allocation {
                kind: AllocationKind::Object { alloc },
            } => match inputs.facts.allocation_may_park_receiver(init) {
                true => false,
                false => match alloc.escape {
                    AllocEscape::Escapes => true,
                    AllocEscape::Confined | AllocEscape::OutlivesItsSlot => {
                        inputs.moved_out.contains(&local)
                    }
                    AllocEscape::Unproven | AllocEscape::EscapesToJoinedTasks => false,
                },
            },
            FreshStorage::HandedOverCall => inputs.moved_out.contains(&local),
            // An array carries no escape verdict to tell a departure from a
            // frame-resident buffer, so it keeps the body-wide answer.
            FreshStorage::Allocation {
                kind: AllocationKind::HeapArray | AllocationKind::FrameReclaimedArray,
            }
            | FreshStorage::NotFresh { .. } => false,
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
        let in_stmts = block.stmts[index + 1..].iter().any(|stmt| {
            let mut scan = BeyondUse::new(local, facts);
            scan.visit_stmt(stmt);
            scan.found
        });
        in_stmts
            || block.result.as_ref().is_some_and(|tail| {
                let mut scan = BeyondUse::new(local, facts);
                scan.visit_expr(tail);
                scan.found
            })
    }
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
#[derive(Debug, Default)]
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
            let mut scan = BeyondUse::new(local, facts);
            scan.visit_stmt(stmt);
            scan.found
        })
    }

    /// [`Self::leaving_in_stmt`] for a block's tail expression.
    pub(in super::super) fn leaving_in_expr(
        &mut self,
        expr: &HirExpr,
        facts: &OwnershipFacts,
    ) -> Vec<LocalId> {
        self.take_leaving(|local| {
            let mut scan = BeyondUse::new(local, facts);
            scan.visit_expr(expr);
            scan.found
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

/// Whether one binding appears anywhere but in a use that keeps it here.
struct BeyondUse<'a> {
    local: LocalId,
    facts: &'a OwnershipFacts,
    found: bool,
}

impl<'a> BeyondUse<'a> {
    fn new(local: LocalId, facts: &'a OwnershipFacts) -> Self {
        Self {
            local,
            facts,
            found: false,
        }
    }

    /// `true` when `expr` is the binding itself, the wrappers that keep its
    /// value peeled.
    fn names_it(&self, expr: &HirExpr) -> bool {
        expr.peel_to_local() == Some(self.local)
    }
}

impl HirVisit for BeyondUse<'_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if !self.found {
            walk_hir_stmt(self, stmt);
        }
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        if self.found {
            return;
        }
        match &expr.kind {
            HirExprKind::Local(read) if *read == self.local => self.found = true,
            // A launch, a closure or a coroutine may read the binding after the
            // statement ends, or capture it without naming it in its body.
            HirExprKind::Spawn(_)
            | HirExprKind::AsyncBlock(_)
            | HirExprKind::CoroCreate(_)
            | HirExprKind::JoinCreate(_)
            | HirExprKind::Closure(_)
            | HirExprKind::Lambda(_) => self.found = true,
            HirExprKind::Field(field) | HirExprKind::SafeField(field)
                if self.names_it(&field.receiver) && expr.ty.names_no_storage() => {}
            HirExprKind::Index(index)
                if self.names_it(&index.receiver) && expr.ty.names_no_storage() =>
            {
                self.visit_expr(&index.idx);
            }
            HirExprKind::ArrayLen(len) if self.names_it(&len.receiver) => {}
            HirExprKind::Assign(assign) => match &assign.target {
                HirLValue::Field { receiver, .. } if self.names_it(receiver) => {
                    self.visit_expr(&assign.value);
                }
                HirLValue::Index { receiver, idx, .. } if self.names_it(receiver) => {
                    self.visit_expr(idx);
                    self.visit_expr(&assign.value);
                }
                HirLValue::Local(_)
                | HirLValue::Param(_)
                | HirLValue::Field { .. }
                | HirLValue::Index { .. }
                | HirLValue::Deref(_)
                | HirLValue::Error => walk_hir_expr(self, expr),
            },
            HirExprKind::Call(call) => {
                if let HirCallTarget::Indirect(callee) = &call.target {
                    self.visit_expr(callee);
                }
                for (i, arg) in call.args.iter().enumerate() {
                    let lent =
                        self.names_it(arg) && self.facts.lends_arg(&call.target, i, &expr.ty);
                    if !lent {
                        self.visit_expr(arg);
                    }
                }
            }
            // Another binding's read, a projection of something else, and every
            // form whose operands run now: what matters is in the operands.
            HirExprKind::Local(_)
            | HirExprKind::Field(_)
            | HirExprKind::SafeField(_)
            | HirExprKind::Index(_)
            | HirExprKind::ArrayLen(_)
            | HirExprKind::IntLiteral(_)
            | HirExprKind::FloatLiteral(_)
            | HirExprKind::BoolLiteral(_)
            | HirExprKind::CharLiteral(_)
            | HirExprKind::StringLiteral(_)
            | HirExprKind::NullLiteral
            | HirExprKind::Param(_)
            | HirExprKind::Global(_)
            | HirExprKind::ScopedPath { .. }
            | HirExprKind::EnumCtor { .. }
            | HirExprKind::SelfExpr
            | HirExprKind::ArithBinary(_)
            | HirExprKind::CmpBinary(_)
            | HirExprKind::LogicBinary(_)
            | HirExprKind::BitBinary(_)
            | HirExprKind::RangeBinary(_)
            | HirExprKind::StringConcat { .. }
            | HirExprKind::Unary(_)
            | HirExprKind::Compound(_)
            | HirExprKind::IncDec(_)
            | HirExprKind::Cast(_)
            | HirExprKind::TypeCheck(_)
            | HirExprKind::Block(_)
            | HirExprKind::Ternary(_)
            | HirExprKind::Match(_)
            | HirExprKind::NullCoalesce(_)
            | HirExprKind::MatchType(_)
            | HirExprKind::StructInit(_)
            | HirExprKind::ArrayInit(_)
            | HirExprKind::TupleInit(_)
            | HirExprKind::TupleAccess { .. }
            | HirExprKind::HeapArrayInit { .. }
            | HirExprKind::ArrayConcat { .. }
            | HirExprKind::ArrayRepeat { .. }
            | HirExprKind::NewArray(_)
            | HirExprKind::HeapAlloc(_)
            | HirExprKind::StackAlloc(_)
            | HirExprKind::ArenaAlloc(_)
            | HirExprKind::SharedAlloc(_)
            | HirExprKind::ShareOwned(_)
            | HirExprKind::RefcountInc { .. }
            | HirExprKind::RefcountDec { .. }
            | HirExprKind::TryUnwrapShared(_)
            | HirExprKind::Downgrade(_)
            | HirExprKind::UpgradeWeak(_)
            | HirExprKind::WeakDec(_)
            | HirExprKind::Deref(_)
            | HirExprKind::AddrOf(_)
            | HirExprKind::Prefetch(_)
            | HirExprKind::LayoutQuery(_)
            | HirExprKind::Await(_)
            | HirExprKind::AwaitTimeout(_)
            | HirExprKind::HandleIsDone(_)
            | HirExprKind::HandleIsAlive(_)
            | HirExprKind::FnValue(_)
            | HirExprKind::EnvCapture(_)
            | HirExprKind::Error => walk_hir_expr(self, expr),
        }
    }
}

impl Walker<'_> {
    /// Before `stmt` is walked: take off the release of every watched binding
    /// of this block the statement may hand on, so no exit at or after it
    /// releases a value somebody else now holds.
    pub(in super::super) fn release_leaving_bindings_before(&mut self, stmt: &HirStmt) {
        let facts = self.tables.exit_retention.facts;
        for local in self.departure_watch.leaving_in_stmt(stmt, facts) {
            self.withdraw_release(local, Withheld::MovedOut);
        }
    }

    /// [`Self::release_leaving_bindings_before`] for a block's tail.
    pub(in super::super) fn release_leaving_bindings_before_tail(&mut self, tail: &HirExpr) {
        let facts = self.tables.exit_retention.facts;
        for local in self.departure_watch.leaving_in_expr(tail, facts) {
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
