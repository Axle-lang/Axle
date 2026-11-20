//! Which locals a call hands to its callee for good.
//!
//! One question, asked by two readers that must agree: the pre-walk that
//! withholds a moved name's release for the whole body
//! ([`super::moved_out`]), and the walk that gives a rebound name its release
//! back after the move ([`super::hand_release`]). Both ask this type, so the
//! set one withholds is exactly the set the other may re-arm.
//!
//! Entry: a `Call` expression, as the author wrote it. Exit: the locals passed
//! in a position the callee keeps — conservative towards leaking, because an
//! unknown callee counts as keeping its argument.

use std::collections::{HashMap, HashSet};

use axle_hir::{
    FunctionId, HirCallTarget, HirExpr, HirExprKind, HirNodeId, HirType, LocalId, TypeId,
};
use axle_hir_facts::ownership::retention::OwnershipFacts;

use crate::hir_analyses::memory::launch_result::{result_may_borrow_arguments, ResultProofs};

/// The program tables that say whether a call keeps an argument past its return.
#[derive(Clone, Copy)]
pub(in super::super) struct CallMoves<'a> {
    /// Callee parameter ownership, and call-target resolution.
    pub(in super::super) facts: &'a OwnershipFacts,
    /// What a call's result hands its consumer — read to tell an `async`
    /// argument the frame takes over from one it leaves with the caller.
    pub(in super::super) results: ResultProofs<'a>,
    /// The classes whose instances are a registry index rather than storage
    /// ([`axle_hir::HirProgram::stdlib_handle_teardowns`]). Passing one is a
    /// copy of that index, so no argument position moves it.
    pub(in super::super) handle_classes: &'a HashMap<TypeId, FunctionId>,
}

impl CallMoves<'_> {
    /// The locals `call` hands over, one entry per argument position that
    /// names a local and that the callee keeps. Empty when `call` is not a
    /// call.
    pub(in super::super) fn moved_arguments(&self, call: &HirExpr) -> Vec<LocalId> {
        self.moved_argument_positions(call)
            .into_iter()
            .map(|(_, local)| local)
            .collect()
    }

    /// [`Self::moved_arguments`] with the position each local is passed at.
    pub(in super::super) fn moved_argument_positions(
        &self,
        call: &HirExpr,
    ) -> Vec<(usize, LocalId)> {
        let HirExprKind::Call(c) = &call.kind else {
            return Vec::new();
        };
        c.args
            .iter()
            .enumerate()
            .filter(|(index, _)| self.keeps_argument(call, *index))
            .filter_map(|(index, arg)| arg.peel_to_local().map(|local| (index, local)))
            .collect()
    }

    /// `true` when `call` keeps its argument at `index` past the call, whatever
    /// that argument is; `false` when `call` is not a call or has no such
    /// argument.
    pub(in super::super) fn keeps_argument(&self, call: &HirExpr, index: usize) -> bool {
        let HirExprKind::Call(c) = &call.kind else {
            return false;
        };
        c.args
            .get(index)
            .is_some_and(|arg| self.call_keeps_arg(call, &c.target, index, &arg.ty))
    }

    /// The call nodes on the spine of `expr` ([`Self::spine_moves`]).
    pub(in super::super) fn spine_calls(&self, expr: &HirExpr) -> HashSet<HirNodeId> {
        let mut calls = HashSet::new();
        for_each_spine_call(expr, &mut |call| {
            calls.insert(call.id);
        });
        calls
    }

    /// The locals handed over by a call that `expr` evaluates unconditionally:
    /// `expr` itself, a call nested in its arguments or in an operand of an
    /// arithmetic, comparison, bitwise or unary operator, or the call it stores.
    ///
    /// A call reached through a branch, a short-circuit, a loop condition or a
    /// cast is not on this spine — whether it runs at all depends on a path the
    /// statement does not fix.
    pub(in super::super) fn spine_moves(&self, expr: &HirExpr) -> Vec<LocalId> {
        let mut moved = Vec::new();
        for_each_spine_call(expr, &mut |call| {
            moved.extend(self.moved_arguments(call));
        });
        moved
    }

    /// `true` when `ty` names a stdlib handle class — an `i64` registry index,
    /// which every position copies rather than moves.
    fn is_handle_class(&self, ty: &HirType) -> bool {
        ty.sole_owned_class_id()
            .is_some_and(|id| self.handle_classes.contains_key(&id))
    }

    /// `true` when the call through `target` keeps argument `index`, of type
    /// `ty`, past the call: a sync `own` param, or a param of an `async` callee
    /// captured by value into the coroutine frame the `Future` owns. The async
    /// capture is [`OwnershipFacts::retains_arg_async`], the reading the escape
    /// pass takes; below, the frame is shown not to take over the argument when
    /// its result may name it.
    ///
    /// Two kinds answer the narrower `retains_arg` instead, because what the
    /// frame captures is a **copy of a scalar**: the storage behind it gained
    /// no owner and the caller lost none. A strong-refcounted argument is
    /// co-owned; a handle class is an `i64` registry index. Reading either as
    /// moved gives the slot to nobody — the caller withholds, the callee never
    /// adopts.
    ///
    /// An `async` callee whose result may name storage an argument owns takes
    /// that argument over no more than a sync one does: the frame would release
    /// the object under the alias it resolved to. The argument stays with the
    /// caller — the frame files no drop for it
    /// ([`crate::hir_passes::concurrency::async_lowering`] reads the same
    /// predicate) — so the caller must not withhold its release here.
    ///
    /// The refinement touches the **async-only** capture alone. A parameter the
    /// callee declares `own` keeps its argument as it always did, sync or async
    /// (`retains_arg` is the rung that says so), because the callee's body
    /// releases what it took.
    fn call_keeps_arg(
        &self,
        call: &HirExpr,
        target: &HirCallTarget,
        index: usize,
        ty: &HirType,
    ) -> bool {
        if ty.is_strong_refcounted() || self.is_handle_class(ty) {
            return self.facts.retains_arg(target, index);
        }
        let kept = self.facts.retains_arg_async(target, index);
        if !kept || self.facts.retains_arg(target, index) {
            return kept;
        }
        !self.result_may_borrow_arguments(call)
    }

    /// `true` when the value `call` resolves to may name storage one of its
    /// arguments owns, read off the call's own result type and the proof it
    /// hands a fresh value over.
    fn result_may_borrow_arguments(&self, call: &HirExpr) -> bool {
        result_may_borrow_arguments(&call.ty, self.results.launched_hands_over(call))
    }
}

/// Visit each call on the spine of `expr`, arguments before the call that
/// takes them: the one shape [`CallMoves::spine_moves`] and
/// [`CallMoves::spine_calls`] both follow, so the walk's mark ahead of a
/// statement and the mark at an argument never claim the same call.
///
/// An operator that is not a short-circuit evaluates both operands whenever it
/// runs, so `take(c) + 1` moves `c` as surely as `take(c)` does.
///
/// Every other kind ends the spine: a short-circuit, a branch, a loop body or a
/// deferred body runs on some paths only, and a leaf holds no call. The match
/// names every kind, so a new one must choose a side before it compiles — a kind
/// wrongly left off the spine leaks, one wrongly put on it double-frees.
fn for_each_spine_call(expr: &HirExpr, visit: &mut impl FnMut(&HirExpr)) {
    match &expr.kind {
        HirExprKind::Assign(assign) => for_each_spine_call(&assign.value, visit),
        HirExprKind::Call(call) => {
            for arg in &call.args {
                for_each_spine_call(arg, visit);
            }
            visit(expr);
        }
        HirExprKind::ArithBinary(binary) => {
            for_each_spine_call(&binary.lhs, visit);
            for_each_spine_call(&binary.rhs, visit);
        }
        HirExprKind::CmpBinary(binary) => {
            for_each_spine_call(&binary.lhs, visit);
            for_each_spine_call(&binary.rhs, visit);
        }
        HirExprKind::BitBinary(binary) => {
            for_each_spine_call(&binary.lhs, visit);
            for_each_spine_call(&binary.rhs, visit);
        }
        HirExprKind::Unary(unary) => for_each_spine_call(&unary.operand, visit),
        HirExprKind::IntLiteral(_)
        | HirExprKind::FloatLiteral(_)
        | HirExprKind::BoolLiteral(_)
        | HirExprKind::CharLiteral(_)
        | HirExprKind::StringLiteral(_)
        | HirExprKind::NullLiteral
        | HirExprKind::Local(_)
        | HirExprKind::Param(_)
        | HirExprKind::Global(_)
        | HirExprKind::Field(_)
        | HirExprKind::SafeField(_)
        | HirExprKind::Index(_)
        | HirExprKind::ArrayLen(_)
        | HirExprKind::ScopedPath { .. }
        | HirExprKind::EnumCtor { .. }
        | HirExprKind::SelfExpr
        | HirExprKind::LogicBinary(_)
        | HirExprKind::RangeBinary(_)
        | HirExprKind::StringConcat { .. }
        | HirExprKind::StackAlloc(_)
        | HirExprKind::ArenaAlloc(_)
        | HirExprKind::HeapAlloc(_)
        | HirExprKind::SharedAlloc(_)
        | HirExprKind::NewArray(_)
        | HirExprKind::StructInit(_)
        | HirExprKind::ArrayInit(_)
        | HirExprKind::HeapArrayInit { .. }
        | HirExprKind::ArrayRepeat { .. }
        | HirExprKind::ArrayConcat { .. }
        | HirExprKind::TupleInit(_)
        | HirExprKind::TupleAccess { .. }
        | HirExprKind::Block(_)
        | HirExprKind::Ternary(_)
        | HirExprKind::Match(_)
        | HirExprKind::MatchType(_)
        | HirExprKind::NullCoalesce(_)
        | HirExprKind::Compound(_)
        | HirExprKind::IncDec(_)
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
        | HirExprKind::AsyncBlock(_)
        | HirExprKind::Await(_)
        | HirExprKind::HandleIsDone(_)
        | HirExprKind::HandleIsAlive(_)
        | HirExprKind::AwaitTimeout(_)
        | HirExprKind::CoroCreate(_)
        | HirExprKind::JoinCreate(_)
        | HirExprKind::Lambda(_)
        | HirExprKind::FnValue(_)
        | HirExprKind::Closure(_)
        | HirExprKind::EnvCapture(_)
        | HirExprKind::Prefetch(_)
        | HirExprKind::Error => {}
    }
}
