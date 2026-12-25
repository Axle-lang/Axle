//! The consumer-side proof: which handles of one function are followed to a
//! launch proven to hand its value over.
//!
//! An `await` holds a handle, and a handle says nothing about the launch
//! behind it. This follows one through the function's locals — those every
//! write of which is such a launch — and answers no for a handle that came
//! from anywhere else.
//!
//! Entry: one function body, read-only. Exit: [`AwaitedValues`], which owns
//! what it computed and borrows nothing of the body.

use std::collections::{HashMap, HashSet};

use axle_hir_core::ids::{FunctionId, LocalId};
use axle_hir_core::ty::HirType;

use axle_hir::expr::{CaptureSource, HirExpr, HirExprKind, HirLValue};
use axle_hir::program::HirFunction;
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};
use axle_hir::visitor::{
    walk_hir_block, walk_hir_expr, walk_hir_function, walk_hir_lvalue, walk_hir_stmt, HirVisit,
};

use axle_sema_facts::place::addr_taken;
use axle_sema_kernel::dataflow::conjunctive::KeyedRequirements;

use super::proofs::{HandleSources, ResultProofs};

/// The handles of one function whose launch is proven to hand its value to
/// the consumer.
pub(crate) struct AwaitedValues<'a> {
    proofs: ResultProofs<'a>,
    /// Locals every value of which is such a handle, or an array of them, with
    /// what each of their writes put there.
    proven: HashMap<LocalId, Vec<HandleSources>>,
    /// Locals every value of which is the handle of a join.
    joins: HashSet<LocalId>,
}

impl<'a> AwaitedValues<'a> {
    /// No local followed: only a launch written at the consuming site is seen.
    pub(crate) fn untraced(proofs: ResultProofs<'a>) -> Self {
        Self {
            proofs,
            proven: HashMap::new(),
            joins: HashSet::new(),
        }
    }

    /// Follow every handle-carrying local of `f`; a body that keeps no handle in a
    /// local has none to follow, and is not walked.
    pub(crate) fn of(f: &HirFunction, proofs: ResultProofs<'a>) -> Self {
        if !f.locals.iter().any(|local| keeps_a_handle(&local.ty)) {
            return Self::untraced(proofs);
        }
        let writes = Writes::of(f, proofs);
        Self {
            proofs,
            joins: writes.join_locals(),
            proven: writes.into_proven_locals(),
        }
    }

    fn holds(&self, sources: &HandleSources) -> bool {
        sources.launches_proven() && sources.locals.iter().all(|l| self.proven.contains_key(l))
    }

    fn sources_of(&self, future: &HirExpr) -> HandleSources {
        let mut sources = HandleSources::default();
        self.proofs.summarise(future, &mut sources);
        sources
    }

    /// `true` when every handle `future` evaluates to — or holds, for an array
    /// of them — resolves to a value its consumer owns.
    pub(crate) fn hands_over(&self, future: &HirExpr) -> bool {
        self.holds(&self.sources_of(future))
    }

    /// `true` when `value` is an `await` or a `.timeout(ms)` whose result this
    /// frame owns.
    ///
    /// A join's result array is minted by the join as it narrows the children,
    /// so its buffer is the awaiter's whatever the children were; whether its
    /// slots are is [`Self::join_slots_owned`]'s question.
    pub(crate) fn awaited_owned(&self, value: &HirExpr) -> bool {
        value
            .awaited_future()
            .is_some_and(|future| self.is_join(future) || self.hands_over(future))
    }

    /// `true` when `value` awaits a join and every child it joins hands its value
    /// over, so each slot of the result is the awaiter's.
    pub(crate) fn join_slots_owned(&self, value: &HirExpr) -> bool {
        value
            .awaited_future()
            .is_some_and(|future| self.is_join(future) && self.hands_over(future))
    }

    /// `true` when `value` waits for one launch, and whichever it is runs a
    /// function `accepts` takes: a verdict on what a function returns then holds
    /// for `value`.
    ///
    /// A join answers `false`: it mints an array of its own around what the
    /// functions return.
    pub(crate) fn returned_by_only(
        &self,
        value: &HirExpr,
        accepts: impl Fn(FunctionId) -> bool,
    ) -> bool {
        let Some(future) = value.awaited_future().filter(|f| !self.is_join(f)) else {
            return false;
        };
        let sources = self.sources_of(future);
        let accepted = self.locals_filled_by_only(&accepts);
        self.holds(&sources)
            && sources.launches_only(&accepts)
            && sources.locals.iter().all(|local| accepted.contains(local))
    }

    /// The followed locals that only ever hold launches of functions `accepts`
    /// takes.
    fn locals_filled_by_only(&self, accepts: impl Fn(FunctionId) -> bool) -> HashSet<LocalId> {
        let mut system = KeyedRequirements::over(self.proven.keys().copied());
        for (local, writes) in &self.proven {
            for handles in writes {
                if !handles.launches_only(&accepts) {
                    system.refute(*local);
                }
                for read in &handles.locals {
                    system.require(*local, *read);
                }
            }
        }
        system.holding()
    }

    /// `true` when `future` is the handle of a join, minted here or kept in a
    /// local that holds nothing else.
    fn is_join(&self, future: &HirExpr) -> bool {
        match JoinSource::of(future) {
            JoinSource::Minted => true,
            JoinSource::Copied(local) => self.joins.contains(&local),
            JoinSource::Unknown => false,
        }
    }
}

/// Where a value read as the handle of a join comes from.
enum JoinSource {
    /// A `Future::all` written there.
    Minted,
    /// Whatever this local holds.
    Copied(LocalId),
    /// Anything else: a launch, a parameter, a field.
    Unknown,
}

impl JoinSource {
    #[allow(clippy::wildcard_enum_match_arm)] // every other form may be any handle
    fn of(handle: &HirExpr) -> Self {
        match &handle.peel_transparent().kind {
            HirExprKind::JoinCreate(_) => Self::Minted,
            HirExprKind::Local(local) => Self::Copied(*local),
            _ => Self::Unknown,
        }
    }
}

/// What one write puts in a local.
struct Write {
    handles: HandleSources,
    join: JoinSource,
}

/// `true` for a handle, or an array of them.
fn keeps_a_handle(ty: &HirType) -> bool {
    matches!(ty.peel_nullable(), HirType::Future(_)) || is_handle_array(ty)
}

/// `true` for an array whose elements are handles, at any depth.
fn is_handle_array(ty: &HirType) -> bool {
    let HirType::Array { elem, .. } = ty.peel_nullable() else {
        return false;
    };
    keeps_a_handle(elem)
}

/// Every write into a local, and every local whose contents could change without
/// one.
struct Writes<'a> {
    proofs: ResultProofs<'a>,
    handle_arrays: HashSet<LocalId>,
    by_local: HashMap<LocalId, Vec<Write>>,
    /// Locals written where no write is recorded: an address taken, a capture, a
    /// compound store, an argument a `mut` parameter may write back through, and
    /// an array of handles that is more than indexed, measured or joined.
    poisoned: HashSet<LocalId>,
}

impl<'a> Writes<'a> {
    /// The writes of `f`'s body.
    fn of(f: &HirFunction, proofs: ResultProofs<'a>) -> Self {
        let mut writes = Self {
            proofs,
            handle_arrays: f
                .locals
                .iter()
                .filter(|local| is_handle_array(&local.ty))
                .map(|local| local.id)
                .collect(),
            by_local: HashMap::new(),
            poisoned: addr_taken::collect(&f.body).locals,
        };
        walk_hir_function(&mut writes, f);
        writes
    }

    /// The locals that only ever hold a proven handle, with their writes.
    ///
    /// A value enters a local through a write, so a local holds when each of its
    /// writes does: the launches it names are proven, and so are the locals it
    /// reads.
    fn into_proven_locals(self) -> HashMap<LocalId, Vec<HandleSources>> {
        let proven = self.locals_where_every_write(|local, write, system| {
            if !write.handles.launches_proven() {
                system.refute(local);
            }
            for read in &write.handles.locals {
                system.require(local, *read);
            }
        });
        self.by_local
            .into_iter()
            .filter(|(local, _)| proven.contains(local))
            .map(|(local, writes)| (local, writes.into_iter().map(|w| w.handles).collect()))
            .collect()
    }

    /// The locals that only ever hold the handle of a join.
    fn join_locals(&self) -> HashSet<LocalId> {
        self.locals_where_every_write(|local, write, system| match write.join {
            JoinSource::Minted => {}
            JoinSource::Copied(from) => system.require(local, from),
            JoinSource::Unknown => system.refute(local),
        })
    }

    /// The locals the scan sees every write of, and none of whose writes
    /// `constrain` refutes, directly or through a local it requires.
    fn locals_where_every_write(
        &self,
        constrain: impl Fn(LocalId, &Write, &mut KeyedRequirements<LocalId>),
    ) -> HashSet<LocalId> {
        let followed = self.by_local.keys().copied();
        let mut system =
            KeyedRequirements::over(followed.filter(|local| !self.poisoned.contains(local)));
        for (local, writes) in &self.by_local {
            for write in writes {
                constrain(*local, write, &mut system);
            }
        }
        system.holding()
    }

    fn record(&mut self, local: LocalId, value: &HirExpr) {
        let mut handles = HandleSources::default();
        self.proofs.summarise(value, &mut handles);
        let join = JoinSource::of(value);
        self.by_local
            .entry(local)
            .or_default()
            .push(Write { handles, join });
    }

    /// The handle array a bare read names, when it names one.
    fn handle_array(&self, expr: &HirExpr) -> Option<LocalId> {
        let HirExprKind::Local(local) = expr.kind else {
            return None;
        };
        self.handle_arrays.contains(&local).then_some(local)
    }
}

impl HirVisit for Writes<'_> {
    /// A block yielding a handle array hands it to whatever binds the block —
    /// the shape an array literal lowers to — and its scope ends there, so
    /// the yield is not an exposure.
    fn visit_block(&mut self, block: &HirBlock) {
        let yields_handle_array = block
            .result
            .as_deref()
            .is_some_and(|tail| self.handle_array(tail).is_some());
        if yields_handle_array {
            block.stmts.iter().for_each(|stmt| self.visit_stmt(stmt));
        } else {
            walk_hir_block(self, block);
        }
    }

    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::VariableDecl(decl) = &stmt.kind {
            if let Some(init) = &decl.init {
                self.record(decl.local, init);
            }
        }
        walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        match &expr.kind {
            HirExprKind::Assign(assign) => {
                if let Some(local) = assign.target.local_root() {
                    self.record(local, &assign.value);
                }
            }

            // A write the table cannot read the value of.
            HirExprKind::Compound(_) | HirExprKind::IncDec(_) => {
                if let Some(local) = expr.lvalue_write_target().and_then(HirLValue::local_root) {
                    self.poisoned.insert(local);
                }
            }

            // The cleared positions of a handle array: read through, never
            // handed on.
            HirExprKind::Index(index) if self.handle_array(&index.receiver).is_some() => {
                self.visit_expr(&index.idx);
                return;
            }
            HirExprKind::ArrayLen(len) if self.handle_array(&len.receiver).is_some() => return,
            HirExprKind::JoinCreate(join) => {
                if let HirExprKind::ArrayConcat { segments, .. } = &join.futures.kind {
                    for segment in segments {
                        if self.handle_array(segment.inner()).is_none() {
                            self.visit_expr(segment.inner());
                        }
                    }
                    return;
                }
            }
            HirExprKind::Local(local) if self.handle_arrays.contains(local) => {
                self.poisoned.insert(*local);
            }

            // A callee may write back through a `mut` parameter, a store this
            // walk never sees.
            HirExprKind::Call(call) => {
                for arg in &call.args {
                    if let HirExprKind::Local(local) = arg.peel_transparent().kind {
                        self.poisoned.insert(local);
                    }
                }
            }
            HirExprKind::Index(_)
            | HirExprKind::ArrayLen(_)
            | HirExprKind::Local(_)
            | HirExprKind::ArrayConcat { .. }
            | HirExprKind::IntLiteral(_)
            | HirExprKind::FloatLiteral(_)
            | HirExprKind::BoolLiteral(_)
            | HirExprKind::CharLiteral(_)
            | HirExprKind::StringLiteral(_)
            | HirExprKind::NullLiteral
            | HirExprKind::Param(_)
            | HirExprKind::Global(_)
            | HirExprKind::Field(_)
            | HirExprKind::SafeField(_)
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
            | HirExprKind::StackAlloc(_)
            | HirExprKind::ArenaAlloc(_)
            | HirExprKind::HeapAlloc(_)
            | HirExprKind::SharedAlloc(_)
            | HirExprKind::NewArray(_)
            | HirExprKind::StructInit(_)
            | HirExprKind::ArrayInit(_)
            | HirExprKind::HeapArrayInit { .. }
            | HirExprKind::ArrayRepeat { .. }
            | HirExprKind::TupleInit(_)
            | HirExprKind::TupleAccess { .. }
            | HirExprKind::Block(_)
            | HirExprKind::Ternary(_)
            | HirExprKind::Match(_)
            | HirExprKind::MatchType(_)
            | HirExprKind::NullCoalesce(_)
            | HirExprKind::Deref(_)
            | HirExprKind::AddrOf(_)
            | HirExprKind::RefcountInc { .. }
            | HirExprKind::RefcountDec { .. }
            | HirExprKind::ShareOwned(_)
            | HirExprKind::TryUnwrapShared(_)
            | HirExprKind::Downgrade(_)
            | HirExprKind::UpgradeWeak(_)
            | HirExprKind::WeakDec(_)
            | HirExprKind::LayoutQuery(_)
            | HirExprKind::Cast(_)
            | HirExprKind::TypeCheck(_)
            | HirExprKind::Spawn(_)
            | HirExprKind::Await(_)
            | HirExprKind::HandleIsDone(_)
            | HirExprKind::HandleIsAlive(_)
            | HirExprKind::AwaitTimeout(_)
            | HirExprKind::CoroCreate(_)
            | HirExprKind::FnValue(_)
            | HirExprKind::Closure(_)
            | HirExprKind::EnvCapture(_)
            | HirExprKind::Prefetch(_)
            | HirExprKind::Error => {}
        }
        walk_hir_expr(self, expr);
    }

    fn visit_lvalue(&mut self, lvalue: &HirLValue) {
        // The receiver of an element store is the store's target, recorded
        // with its value; only the index is a read.
        if let HirLValue::Index { receiver, idx, .. } = lvalue {
            if self.handle_array(receiver).is_some() {
                self.visit_expr(idx);
                return;
            }
        }
        walk_hir_lvalue(self, lvalue);
    }

    fn visit_capture_source(&mut self, source: &CaptureSource) {
        if let CaptureSource::Local(local) = source {
            self.poisoned.insert(*local);
        }
    }
}
