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
            .filter(|(index, arg)| self.call_keeps_arg(call, &c.target, *index, &arg.ty))
            .filter_map(|(index, arg)| arg.peel_to_local().map(|local| (index, local)))
            .collect()
    }

    /// The call nodes on the spine of `expr` ([`Self::spine_moves`]).
    pub(in super::super) fn spine_calls(&self, expr: &HirExpr) -> HashSet<HirNodeId> {
        let mut calls = HashSet::new();
        collect_spine_calls(expr, &mut calls);
        calls
    }

    /// The locals handed over by a call that `expr` evaluates unconditionally:
    /// `expr` itself, a call nested in its arguments, or the call it stores.
    ///
    /// A call reached through a branch, a short-circuit, a loop condition or a
    /// cast is not on this spine — whether it runs at all depends on a path the
    /// statement does not fix.
    pub(in super::super) fn spine_moves(&self, expr: &HirExpr) -> Vec<LocalId> {
        let mut moved = Vec::new();
        self.collect_spine(expr, &mut moved);
        moved
    }

    fn collect_spine(&self, expr: &HirExpr, moved: &mut Vec<LocalId>) {
        if let HirExprKind::Assign(assign) = &expr.kind {
            self.collect_spine(&assign.value, moved);
        } else if let HirExprKind::Call(call) = &expr.kind {
            for arg in &call.args {
                self.collect_spine(arg, moved);
            }
            moved.extend(self.moved_arguments(expr));
        }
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

/// Gather the call nodes on the spine of `expr`: the shape
/// [`CallMoves::spine_moves`] follows, through a store's value and a call's
/// arguments.
fn collect_spine_calls(expr: &HirExpr, calls: &mut HashSet<HirNodeId>) {
    if let HirExprKind::Assign(assign) = &expr.kind {
        collect_spine_calls(&assign.value, calls);
    } else if let HirExprKind::Call(call) = &expr.kind {
        calls.insert(expr.id);
        for arg in &call.args {
            collect_spine_calls(arg, calls);
        }
    }
}
