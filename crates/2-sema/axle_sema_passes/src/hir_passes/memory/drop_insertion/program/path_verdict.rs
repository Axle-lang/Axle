//! What one return path hands the caller: the judgement
//! [`returns_fresh`](super::returns_fresh) folds over every `return` of a body,
//! under the callee verdicts of the current round.

use std::collections::{HashMap, HashSet};

use axle_hir_core::ids::{LocalId, ParamId};
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::ResultAlias;

use axle_hir::expr::{
    HirCallExpr, HirCallTarget, HirExpr, HirExprKind, HirMatch, HirSpawn, StorageOrigin,
};

use axle_sema_facts::ownership::literal_block;
use axle_sema_facts::ownership::provenance::Premises;
use axle_sema_ownership::provenance::StorageProvenance;

use crate::hir_passes::memory::drop_insertion::bindings::parked_locals::ParkedLocals;
use crate::hir_passes::memory::drop_insertion::bindings::sole_use_temps::{
    LiteralSources, SoleUseTemps,
};
use crate::hir_passes::memory::drop_insertion::bindings::transferred::Transferred;

use super::callee_returns::CalleeReturns;
use super::returns_fresh::ReturnedStorage;

/// What the path analysis reads: the callee verdicts so far, the names the
/// caller transferred in, the slots the body writes after binding them, and
/// the locals found to hold a proven value.
pub(super) struct PathCtx<'a> {
    pub(super) callees: CalleeReturns<'a>,
    /// The `string` temps a returned struct literal may take a buffer over
    /// from ([`SoleUseTemps`]).
    pub(super) temps: &'a SoleUseTemps<'a>,
    pub(super) transferred: &'a Transferred,
    pub(super) written: &'a HashSet<LocalId>,
    /// The locals and parameters the body hands to a second owner: one of them
    /// is not the caller's alone however it was declared or transferred in.
    pub(super) parked: &'a ParkedLocals,
    /// The payload binders `payload_binder_move` stamped
    /// ([`axle_hir::program::HirLocal::binder_owns_payload`]): their union slot is
    /// cleared for the arm, so a returned binder hands the payload out instead
    /// of aliasing what the local enum still releases.
    pub(super) payload_binders: &'a HashSet<LocalId>,
    /// The verdict of the value each local was declared from.
    pub(super) fresh_locals: HashMap<LocalId, ReturnedStorage>,
}

impl PathCtx<'_> {
    /// What this body knows when it asks whether a returned struct literal
    /// takes a value over.
    fn literal_sources(&self) -> LiteralSources<'_> {
        LiteralSources {
            temps: self.temps,
            callees: self.callees,
        }
    }

    /// What a return path asks a struct literal with.
    fn return_sources(&self) -> ReturnSources<'_> {
        ReturnSources {
            shared: self.literal_sources(),
            paths: self,
        }
    }
}

/// The [`Premises`] of a return path: [`LiteralSources`], and the names a returned
/// literal carries out in a field.
///
/// `return Pack { node: a };` is judged as `return a;`: the exit withholds the
/// release of what the literal names, so the caller's release of the value is the
/// one. A name held by two parts, or by a literal that is not the one returned, is
/// parked ([`ParkedLocals`]), which leaves it unproven here.
struct ReturnSources<'a> {
    shared: LiteralSources<'a>,
    paths: &'a PathCtx<'a>,
}

impl ReturnSources<'_> {
    /// `true` when `value` is a name a field may take over and this body solely
    /// owns what it holds.
    ///
    /// Asked of an object and of a buffer of scalars. Who owns the slots of any
    /// other array is a proof of its own, and a `string` has the temps.
    fn carries_out(&self, value: &HirExpr) -> bool {
        let held = value.ty.peel_nullable();
        let one_block = held.is_scalar_buffer() || matches!(held, HirType::HeapOwned(_));
        one_block
            && value.reads_whole_binding()
            && self
                .paths
                .storage_of(value.peel_casts())
                .caller_solely_owns()
    }
}

impl Premises for ReturnSources<'_> {
    fn of_local(&self, local: LocalId) -> StorageProvenance {
        self.shared.of_local(local)
    }

    fn of_field(&self, value: &HirExpr) -> StorageProvenance {
        match self.carries_out(value) {
            true => StorageProvenance::HandedOver,
            false => self.provenance_of(value),
        }
    }

    fn owns_nothing(&self, ty: &HirType) -> bool {
        self.shared.owns_nothing(ty)
    }

    fn call_hands_over(&self, target: &HirCallTarget) -> bool {
        self.shared.call_hands_over(target)
    }
}

impl PathCtx<'_> {
    /// An allocation made here ([`FreshAlloc`](ReturnedStorage::FreshAlloc)),
    /// storage transferred in or handed over by a callee
    /// ([`SoleOwner`](ReturnedStorage::SoleOwner) at least), or nothing proven.
    ///
    /// An array literal of pointers is asked ahead of the peel: it is a block
    /// that binds a buffer, fills it and yields it, and the peel would leave the
    /// buffer's bare name. Who owns the elements is the array's own question.
    ///
    /// Every shape not listed is unproven, which leaks and never frees twice.
    pub(super) fn storage_of(&self, value: &HirExpr) -> ReturnedStorage {
        if literal_block::fills_a_buffer_it_allocated(value.peel_casts()) {
            return ReturnedStorage::FreshAlloc;
        }
        let leaf = value.peel_transparent();
        if self.is_a_value_owned_whole(leaf) {
            return ReturnedStorage::FreshAlloc;
        }
        match &leaf.kind {
            HirExprKind::EnumCtor { payload, .. } => self.payload_storage(payload),
            HirExprKind::Downgrade(_) | HirExprKind::TryUnwrapShared(_) => {
                ReturnedStorage::FreshAlloc
            }
            // Nothing to release: the other paths decide the verdict.
            HirExprKind::NullLiteral => ReturnedStorage::FreshAlloc,
            HirExprKind::Local(local) => self.local_storage(*local),
            HirExprKind::Param(param) => self.param_storage(*param),
            HirExprKind::Call(call) => self.call_storage(call),
            HirExprKind::Spawn(launch) => self.launch_storage(launch),
            HirExprKind::Await(wait) => self.awaited_storage(&wait.future),
            HirExprKind::AwaitTimeout(wait) => self.awaited_storage(&wait.future),
            HirExprKind::Match(m) => self.match_storage(m),
            HirExprKind::Ternary(_) | HirExprKind::MatchType(_) | HirExprKind::NullCoalesce(_) => {
                leaf.value_leaves()
                    .into_iter()
                    .map(|branch| self.storage_of(branch))
                    .fold(ReturnedStorage::FreshAlloc, ReturnedStorage::meet)
            }
            _ => ReturnedStorage::Unproven,
        }
    }

    /// `true` when `leaf` is an allocation made here, or a literal over parts this
    /// body made or was handed. A literal lies in the return slot, so it is new
    /// however its parts were obtained.
    fn is_a_value_owned_whole(&self, leaf: &HirExpr) -> bool {
        let provenance = self.return_sources().provenance_of(leaf);
        match leaf.storage_origin() {
            StorageOrigin::StructLiteral(_) | StorageOrigin::EnumLiteral(_) => {
                provenance.becomes_a_part()
            }
            _ => provenance.made_here(),
        }
    }

    /// The weakest of what an enum value takes over. Releasing the enum releases
    /// every payload, so one operand somebody else releases leaves the whole value
    /// unproven (`return E::V(h.part)`).
    fn payload_storage(&self, payload: &[HirExpr]) -> ReturnedStorage {
        payload
            .iter()
            .filter(|operand| operand.ty.enum_payload_is_taken_over())
            .filter(|operand| {
                !self
                    .return_sources()
                    .provenance_of(operand)
                    .becomes_a_part()
            })
            .map(|operand| self.storage_of(operand))
            .fold(ReturnedStorage::FreshAlloc, ReturnedStorage::meet)
    }

    /// A local yields what it was filled with, or what the caller transferred in.
    ///
    /// A local written again after its `let` (`let m = new T(); m = other; return
    /// m;`) may hold a borrow the caller still releases, so its declaration proves
    /// nothing. [`FreshLocals`](super::fresh_locals::FreshLocals) keeps it only
    /// when every write is a plain store of a proven value; [`Transferred`] never
    /// does.
    fn local_storage(&self, local: LocalId) -> ReturnedStorage {
        let transferred = self.transferred.locals.contains(&local) && !self.parked.contains(local);
        match (self.fresh_locals.get(&local), transferred) {
            (Some(filled_with), _) => *filled_with,
            (None, true) => ReturnedStorage::SoleOwner,
            (None, false) => ReturnedStorage::Unproven,
        }
    }

    fn param_storage(&self, param: ParamId) -> ReturnedStorage {
        let transferred =
            self.transferred.params.contains(&param) && !self.parked.contains_param(param);
        match transferred {
            true => ReturnedStorage::SoleOwner,
            false => ReturnedStorage::Unproven,
        }
    }

    /// A `spawn` stands for the value it resolves to, so a handle kept in a local
    /// is followed from its launch to its `await` like any other value.
    fn launch_storage(&self, launch: &HirSpawn) -> ReturnedStorage {
        match launch.runtime.is_pooled() {
            true => self.storage_of(&launch.call),
            false => ReturnedStorage::Unproven,
        }
    }

    /// Waiting for `future` hands back what the call or the launch written there
    /// yields, or the launch a local was filled from.
    ///
    /// A handle the caller transferred in stays unproven: the handle is this
    /// body's, and nothing says who owns the value behind it.
    fn awaited_storage(&self, future: &HirExpr) -> ReturnedStorage {
        let handle = future.peel_transparent();
        match &handle.kind {
            HirExprKind::Call(call) => self.call_storage(call),
            HirExprKind::Spawn(launch) => self.launch_storage(launch),
            HirExprKind::Local(local) => self
                .fresh_locals
                .get(local)
                .copied()
                .unwrap_or(ReturnedStorage::Unproven),
            _ => ReturnedStorage::Unproven,
        }
    }

    /// What a call hands back: the callee's own verdict, or, for a callee whose
    /// result is one of its arguments (`return self`), what that argument is
    /// here. A fresh local handed through `me()` is still this body's alone; the
    /// pointer existed before the call, so the verdict is at most `SoleOwner`.
    fn call_storage(&self, call: &HirCallExpr) -> ReturnedStorage {
        let verdict = self.callees.verdict(&call.target);
        if verdict.caller_solely_owns() {
            return verdict;
        }
        let ResultAlias::Input { index } = self.callees.facts.result_alias(&call.target) else {
            return verdict;
        };
        match call
            .args
            .get(index)
            .map(|argument| self.storage_of(argument))
        {
            Some(handed) if handed.caller_solely_owns() => ReturnedStorage::SoleOwner,
            _ => verdict,
        }
    }

    /// The weakest of what the arms hand back; an arm that leaves the function
    /// hands back nothing.
    ///
    /// An arm that yields one of its payload binders hands the payload out of the
    /// enum. `SoleOwner` rather than `FreshAlloc`: the enum may itself have come
    /// from a callee, which forbids the `noalias` promise. Any other arm is judged
    /// as its own expression.
    fn match_storage(&self, m: &HirMatch) -> ReturnedStorage {
        let owner = PayloadOwner::of(&m.scrutinee);
        m.arms
            .iter()
            .filter(|arm| !arm.body.leaves_join())
            .map(|arm| match arm.yielded_binder() {
                Some(binder) if self.gives_up_payload(owner, binder) => ReturnedStorage::SoleOwner,
                Some(_) => ReturnedStorage::Unproven,
                None => self.storage_of(&arm.body),
            })
            .fold(ReturnedStorage::FreshAlloc, ReturnedStorage::meet)
    }

    /// Whether the enum `binder` was read from no longer releases the payload.
    fn gives_up_payload(&self, owner: PayloadOwner, binder: LocalId) -> bool {
        match owner {
            // `store_away` records such a parameter at the `Sole` rung: the caller
            // has surrendered the enum, and this body never released it.
            PayloadOwner::Parameter => true,
            // The stamp says the union slot is cleared, so the scope-exit teardown
            // finds nothing there.
            PayloadOwner::Local => self.payload_binders.contains(&binder),
            PayloadOwner::Elsewhere => false,
        }
    }
}

/// Who holds the enum a `match` reads its payloads out of.
#[derive(Debug, Clone, Copy)]
enum PayloadOwner {
    Parameter,
    Local,
    /// Any other place, whose payload stays with it.
    Elsewhere,
}

impl PayloadOwner {
    fn of(scrutinee: &HirExpr) -> Self {
        let held_in = scrutinee.peel_transparent();
        match (&held_in.kind, held_in.peel_to_local()) {
            (_, Some(_)) => Self::Local,
            (HirExprKind::Param(_) | HirExprKind::SelfExpr, None) => Self::Parameter,
            _ => Self::Elsewhere,
        }
    }
}
