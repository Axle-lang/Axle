//! Which locals a call hands to its callee for good.
//!
//! One question, asked by two readers that must agree: the pre-walk that
//! withholds a moved name's release for the whole body
//! ([`super::moved_out`]), and the walk that gives a rebound name its release
//! back after the move ([`super::hand_release`]). Both ask this type, so the
//! set one withholds is exactly the set the other may re-arm.
//!
//! Two more readers ask the same door: the departure positions
//! ([`super::value_positions`]) for the holders of an argument
//! ([`CallMoves::argument_holders`]), and the door table a drop flag is planned
//! and marked from ([`super::departure_doors`]), for a call argument as one door
//! among the others a value leaves by.
//!
//! One reader sits outside the pass: the escape walk, which asks
//! [`CallMoves::argument_holders`] whether an awaited call's coroutine frame
//! takes an argument over, so the verdict it stamps on the argument's
//! allocation and the release this pass files for it read one answer.
//!
//! Entry: a `Call` expression, as the author wrote it. Exit: the locals passed
//! in a position the callee keeps — conservative towards leaking, because an
//! unknown callee counts as keeping its argument.

use std::collections::HashMap;

use axle_hir_core::ids::{FunctionId, LocalId, TypeId};
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::LentArguments;

use axle_hir::expr::{HirExpr, HirExprKind};

use axle_sema_facts::ownership::retention::{ArgumentHolders, OwnershipFacts};

use crate::hir_analyses::memory::launch_result::ResultProofs;

/// The program tables that say whether a call keeps an argument past its return.
#[derive(Clone, Copy)]
pub(in crate::hir_passes::memory) struct CallMoves<'a> {
    /// Callee parameter ownership, and call-target resolution.
    pub(in crate::hir_passes::memory) facts: &'a OwnershipFacts,
    /// What a call's result hands its consumer — read to tell a machine
    /// argument the frame takes over from one it leaves with the caller.
    pub(in crate::hir_passes::memory) results: ResultProofs<'a>,
    /// The classes whose instances are a registry index rather than storage
    /// ([`axle_hir::program::HirProgram::stdlib_handle_teardowns`]). Passing one is a
    /// copy of that index, so no argument position moves it.
    pub(in crate::hir_passes::memory) handle_classes: &'a HashMap<TypeId, FunctionId>,
}

impl CallMoves<'_> {
    /// The locals `call` hands over, one entry per argument position that
    /// names a local and that the callee keeps. Empty when `call` is not a
    /// call.
    pub(in super::super) fn moved_arguments(&self, call: &HirExpr) -> Vec<LocalId> {
        let HirExprKind::Call(c) = &call.kind else {
            return Vec::new();
        };
        c.args
            .iter()
            .enumerate()
            .filter(|(index, _)| self.keeps_argument(call, *index))
            .filter_map(|(_, arg)| arg.peel_to_local())
            .collect()
    }

    /// `true` when `call` keeps its argument at `index` past the call, whatever
    /// that argument is; `false` when `call` is not a call or has no such
    /// argument.
    pub(in super::super) fn keeps_argument(&self, call: &HirExpr, index: usize) -> bool {
        let holders = self.argument_holders(call, index);
        holders.callee || holders.coroutine_frame
    }

    /// The parties that hold argument `index` of `call` once it returns: the
    /// one door for "does this call keep the argument", which a release and a
    /// departure both read, so the caller that withholds a release and the
    /// position that states a departure cannot disagree.
    ///
    /// It is [`OwnershipFacts::holders_of`] with the coroutine frame struck
    /// when the frame does not take the argument over:
    ///
    /// - a strong-refcounted argument is co-owned and a handle class is an
    ///   `i64` registry index, so what the frame captures is a copy of a
    ///   scalar: the storage gained no owner and the caller lost none. Reading
    ///   it as moved gives the slot to nobody;
    /// - the creation leaves its borrowed arguments with the caller
    ///   ([`LentArguments::CallerKeeps`]): an `await` consumes the future in
    ///   place, or a launch settles each argument by its own handover;
    /// - a machine callee whose result may name storage an argument owns
    ///   takes that argument over no more than a sync one does, since the frame
    ///   would release the object under the alias it resolved to. The frame
    ///   files no drop for it
    ///   ([`crate::hir_passes::concurrency::machine_lowering`] reads the same
    ///   predicate), so the caller keeps and releases it.
    ///
    /// A parameter the callee declares `own`, or parks, is held by the callee
    /// whatever the frame does, whichever body it is. A frame struck without a proof
    /// would leave two releases of one object, a frame kept without one leaks
    /// it, so the strike is made on the proofs above and nowhere else.
    pub(in crate::hir_passes::memory) fn argument_holders(
        &self,
        call: &HirExpr,
        index: usize,
    ) -> ArgumentHolders {
        let HirExprKind::Call(c) = &call.kind else {
            return ArgumentHolders::NONE;
        };
        let Some(arg) = c.args.get(index) else {
            return ArgumentHolders::NONE;
        };
        let holders = self.facts.holders_of(&c.target, index);
        let copied = arg.ty.is_strong_refcounted() || self.is_handle_class(&arg.ty);
        let frame_takes_over = match c.effect.lent_arguments() {
            LentArguments::CallerKeeps => false,
            LentArguments::FrameTakesOver => {
                holders.coroutine_frame
                    && !copied
                    && !self.results.result_may_borrow_arguments(call)
            }
        };
        ArgumentHolders {
            coroutine_frame: frame_takes_over,
            ..holders
        }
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
        for_each_spine_node(expr, &mut |node| {
            moved.extend(self.moved_arguments(node));
        });
        moved
    }

    /// `true` when `ty` names a stdlib handle class — an `i64` registry index,
    /// which every position copies rather than moves.
    fn is_handle_class(&self, ty: &HirType) -> bool {
        ty.sole_owned_class_id()
            .is_some_and(|id| self.handle_classes.contains_key(&id))
    }
}

/// Visit each node on the spine of `expr` that a value can leave by — a call,
/// a store, an allocation, an enum constructor, a `share` — operands before
/// the node that takes them: the one shape
/// [`CallMoves::spine_moves`] and the door table's spine
/// ([`super::departure_doors::DepartureDoors::spine_nodes`]) both follow, so
/// the walk's mark ahead of a statement and the mark at an operand never claim
/// the same door.
///
/// A store runs whenever its statement does, after its value. An operator that
/// is not a short-circuit evaluates both operands whenever it runs, so
/// `take(c) + 1` moves `c` as surely as `take(c)` does. So does an allocation
/// with its constructor's arguments, an enum constructor with its payload, a
/// `share` with its operand, and an `await` with the future it waits on:
/// `let h = new Holder(a);` hands `a` over whenever it runs.
///
/// Every other kind ends the spine: a short-circuit, a branch, a loop body or a
/// deferred body runs on some paths only, and a leaf holds no door. The match
/// names every kind, so a new one must choose a side before it compiles — a kind
/// wrongly left off the spine leaks, one wrongly put on it double-frees.
pub(in super::super) fn for_each_spine_node(expr: &HirExpr, visit: &mut impl FnMut(&HirExpr)) {
    match &expr.kind {
        HirExprKind::Assign(assign) => {
            for_each_spine_node(&assign.value, visit);
            visit(expr);
        }
        HirExprKind::Call(call) => {
            for arg in &call.args {
                for_each_spine_node(arg, visit);
            }
            visit(expr);
        }
        HirExprKind::ArithBinary(binary) => {
            for_each_spine_node(&binary.lhs, visit);
            for_each_spine_node(&binary.rhs, visit);
        }
        HirExprKind::CmpBinary(binary) => {
            for_each_spine_node(&binary.lhs, visit);
            for_each_spine_node(&binary.rhs, visit);
        }
        HirExprKind::BitBinary(binary) => {
            for_each_spine_node(&binary.lhs, visit);
            for_each_spine_node(&binary.rhs, visit);
        }
        HirExprKind::Unary(unary) => for_each_spine_node(&unary.operand, visit),
        HirExprKind::StackAlloc(alloc)
        | HirExprKind::HeapAlloc(alloc)
        | HirExprKind::SharedAlloc(alloc) => {
            for arg in &alloc.args {
                for_each_spine_node(arg, visit);
            }
            visit(expr);
        }
        HirExprKind::ArenaAlloc(alloc) => {
            for arg in &alloc.args {
                for_each_spine_node(arg, visit);
            }
            visit(expr);
        }
        HirExprKind::EnumCtor { payload, .. } => {
            for value in payload {
                for_each_spine_node(value, visit);
            }
            visit(expr);
        }
        HirExprKind::ShareOwned(inner) => {
            for_each_spine_node(inner, visit);
            visit(expr);
        }
        HirExprKind::Await(awaited) => for_each_spine_node(&awaited.future, visit),
        HirExprKind::AwaitTimeout(awaited) => {
            for_each_spine_node(&awaited.future, visit);
            for_each_spine_node(&awaited.deadline, visit);
        }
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
        | HirExprKind::SelfExpr
        | HirExprKind::LogicBinary(_)
        | HirExprKind::RangeBinary(_)
        | HirExprKind::StringConcat { .. }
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
        | HirExprKind::TryUnwrapShared(_)
        | HirExprKind::Downgrade(_)
        | HirExprKind::UpgradeWeak(_)
        | HirExprKind::WeakDec(_)
        | HirExprKind::LayoutQuery(_)
        | HirExprKind::Cast(_)
        | HirExprKind::TypeCheck(_)
        | HirExprKind::Spawn(_)
        | HirExprKind::HandleIsDone(_)
        | HirExprKind::HandleIsAlive(_)
        | HirExprKind::CoroCreate(_)
        | HirExprKind::JoinCreate(_)
        | HirExprKind::FnValue(_)
        | HirExprKind::Closure(_)
        | HirExprKind::EnvCapture(_)
        | HirExprKind::Prefetch(_)
        | HirExprKind::Error => {}
    }
}
