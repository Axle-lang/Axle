//! What a call hands the caller, over the verdicts of the current round.
//!
//! A `Function` or `Method` target names one body, and its verdict is that
//! body's own (`returns_fresh`). A `TraitMethod` target names none: the
//! receiver's run-time `__type_id` picks the body, so the call's verdict is the
//! **weakest among every body dispatch may reach** — the caller is the result's
//! sole owner only if each declarer hands it over.
//!
//! Entry: the program (for the dispatch rows) and the verdict vector of the
//! round. Exit: one answer per call target, which the return-path analysis, the
//! element reclaim proofs, the ledger's acquisition and `object_sharing` all
//! read. They read it here rather than each resolving a callee, so a target
//! cannot be proven fresh by one reader and aliasing by another.
//!
//! Which way it errs: a target that names no body, a trait with no row, or a row
//! missing its slot answers `Unproven`. That withholds a release — a leak —
//! where guessing would release storage somebody else still owns.
//!
//! # Which way the early table errs
//!
//! [`ProgramCallees::solved_returns`] is solved before `drop_insertion`
//! knows which `own` arrays each body tears down, so it cannot see that a
//! `return arr[i]` out of one hands its element over (`TakenElementOwners`).
//! `drop_insertion` re-solves with that refinement; the early table is the
//! same solve without it, and so proves less, never more. Its three readers —
//! `synth_destructors`'s field payloads and shared slots, `object_sharing`, and
//! `result_alias` — therefore read a call as handing over no more often than
//! the walk does: a leak or a count where the walk would release, never a
//! release the walk would refuse. `drop_insertion` refuses a program where the
//! refined solve loses a verdict the early one had.

use std::ptr;

use axle_hir_core::ids::{FunctionId, LocalId};
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::{FieldSlot, ResultAlias, ReturnedStorage};

use axle_hir::expr::{HirCallTarget, HirExpr, StorageOrigin};
use axle_hir::program::HirProgram;

use axle_sema_facts::call::trait_rows::TraitRows;
use axle_sema_facts::ownership::provenance::Premises;
use axle_sema_facts::ownership::retention::OwnershipFacts;

use crate::hir_passes::memory::drop_insertion::program::returns_fresh;

/// The bodies a call through a trait-typed receiver may run ([`TraitRows`]).
///
/// The rows name the **declared** classes, which is what makes the join sound
/// here: a monomorphised instance is created after this pass and runs a clone of
/// the declaration's body, so the verdict the clone would earn is the one its
/// declaration already earned.
#[derive(Debug, Default)]
pub(in crate::hir_passes) struct TraitDispatch {
    rows: TraitRows,
}

impl TraitDispatch {
    /// The dispatch rows of `program`, gathered by trait.
    pub(in crate::hir_passes) fn of(program: &HirProgram) -> Self {
        Self {
            rows: TraitRows::of(program),
        }
    }

    /// What a call through `target` hands back: the weakest verdict among the
    /// bodies dispatch may reach.
    ///
    /// A target that does not name a trait method, a trait no class declares,
    /// and a row that lacks the body at `method_index` all answer `Unproven`: a
    /// call whose declarer set is not fully known must not read as a vacuous
    /// proof.
    pub(in crate::hir_passes) fn storage(
        &self,
        target: &HirCallTarget,
        proven: &[ReturnedStorage],
    ) -> ReturnedStorage {
        let HirCallTarget::TraitMethod {
            trait_id,
            method_index,
        } = target
        else {
            return ReturnedStorage::Unproven;
        };
        let Some(bodies) = self.rows.bodies(*trait_id, *method_index) else {
            return ReturnedStorage::Unproven;
        };
        let mut weakest = ReturnedStorage::FreshAlloc;
        for body in bodies {
            let Some(handed) = proven.get(body.index()) else {
                return ReturnedStorage::Unproven;
            };
            weakest = weakest.meet(*handed);
        }
        weakest
    }
}

/// One program's call verdicts, owned: the dispatch rows and the solved
/// returns-fresh table a [`CalleeReturns`] reads.
///
/// Built by a pass that asks "does this call hand its result over" without
/// holding the parts, so it reads the answer `drop_insertion` reads rather than
/// resolving callees on its own.
pub(crate) struct ProgramCallees<'a> {
    facts: &'a OwnershipFacts,
    dispatch: TraitDispatch,
    proven: Vec<ReturnedStorage>,
}

impl<'a> ProgramCallees<'a> {
    /// Solve the call verdicts of `program` over `facts`, as a pass that runs
    /// before the teardown walks read them.
    pub(crate) fn solved_returns(program: &HirProgram, facts: &'a OwnershipFacts) -> Self {
        let dispatch = TraitDispatch::of(program);
        let proven = returns_fresh::compute(program, facts, &dispatch);
        Self {
            facts,
            dispatch,
            proven,
        }
    }

    /// `true` when the caller of `function` is its result's only owner, as a
    /// call resolved to it would read.
    pub(crate) fn function_hands_over(&self, function: FunctionId) -> bool {
        self.proven
            .get(function.index())
            .is_some_and(|verdict| verdict.caller_solely_owns())
    }

    /// The view every reader asks through.
    pub(crate) fn returns(&self) -> CalleeReturns<'_> {
        CalleeReturns {
            facts: self.facts,
            proven: &self.proven,
            dispatch: &self.dispatch,
        }
    }
}

/// The verdict of one call target, read over the callee facts and the verdicts of
/// the round.
#[derive(Clone, Copy)]
pub(crate) struct CalleeReturns<'a> {
    /// Resolution and the per-parameter argument conventions.
    pub(crate) facts: &'a OwnershipFacts,
    pub(in crate::hir_passes) proven: &'a [ReturnedStorage],
    pub(in crate::hir_passes) dispatch: &'a TraitDispatch,
}

/// What a reader knows of an expression when it holds the callee verdicts and no
/// body: what each call hands back, and which types own nothing.
impl Premises for CalleeReturns<'_> {
    fn call_hands_over(&self, target: &HirCallTarget) -> bool {
        self.hands_over(target)
    }

    fn owns_nothing(&self, ty: &HirType) -> bool {
        self.facts.store_holds_nothing(ty)
    }
}

impl CalleeReturns<'_> {
    /// The verdict of `target` — see [`ReturnedStorage`].
    pub(in crate::hir_passes) fn verdict(&self, target: &HirCallTarget) -> ReturnedStorage {
        match self.facts.resolve(target) {
            Some(fid) => self
                .proven
                .get(fid.index())
                .copied()
                .unwrap_or(ReturnedStorage::Unproven),
            None => self.dispatch.storage(target, self.proven),
        }
    }

    /// The bodies of this program a call to `target` may run, or `None` when it may
    /// run one that no table names. A builtin and a native import run none.
    pub(in crate::hir_passes) fn bodies_run_by(
        &self,
        target: &HirCallTarget,
    ) -> Option<Vec<FunctionId>> {
        if let Some(body) = self.facts.resolve(target) {
            return Some(vec![body]);
        }
        match target {
            HirCallTarget::TraitMethod {
                trait_id,
                method_index,
            } => {
                let bodies = self.dispatch.rows.bodies(*trait_id, *method_index)?;
                Some(bodies.to_vec())
            }
            HirCallTarget::Builtin(_)
            | HirCallTarget::VectorBuiltin { .. }
            | HirCallTarget::Import(_) => Some(Vec::new()),
            HirCallTarget::Function(_)
            | HirCallTarget::Method { .. }
            | HirCallTarget::Constructor(_)
            | HirCallTarget::Indirect(_) => None,
        }
    }

    /// [`Self::bodies_run_by`], for a reader that must count the bodies of a later program
    /// too: `None` also for a trait slot one can fill.
    pub(in crate::hir_passes) fn every_body_run_by(
        &self,
        target: &HirCallTarget,
    ) -> Option<Vec<FunctionId>> {
        match self.facts.is_open_trait_slot(target) {
            true => None,
            false => self.bodies_run_by(target),
        }
    }

    /// `true` when the caller is the call's only owner and owes its release.
    pub(crate) fn hands_over(&self, target: &HirCallTarget) -> bool {
        self.verdict(target).caller_solely_owns()
    }

    /// `true` when `value` is the result of a call, awaited or not, that leaves
    /// whoever receives it the only owner.
    ///
    /// Read through the casts around the call: `let t : T | null = make();`
    /// receives the same storage under a wider type. A block is not looked
    /// through, since its own releases run before its value is received.
    pub(crate) fn hands_over_value(&self, value: &HirExpr) -> bool {
        let StorageOrigin::Call(call) = value.peel_casts().storage_origin() else {
            return false;
        };
        self.hands_over(&call.target)
    }

    /// The arguments whose storage the value of `expr` may name, when `expr`
    /// is a call whose result the caller does not own alone
    /// ([`OwnershipFacts::arguments_named_by_result`]); empty for any other
    /// expression.
    ///
    /// A handed-over result is the caller's whatever the stamp says: the
    /// returns-fresh verdict is solved over the program as it stands here, and
    /// a function synthesised after the stamp carries none. An `await` of a
    /// call is that call's result ([`HirExpr::produced_by_call`]).
    pub(in crate::hir_passes) fn arguments_named_by<'e>(
        &self,
        expr: &'e HirExpr,
    ) -> Vec<&'e HirExpr> {
        let Some(result) = expr.produced_by_call() else {
            return Vec::new();
        };
        if self.hands_over(&result.call.target) {
            return Vec::new();
        }
        self.facts
            .arguments_named_by_result(result.call, result.read_at)
    }

    /// Every value `value` may name: what it can be through a branch or a cast,
    /// and, behind a call that may hand an argument back, what that argument can
    /// be. The call itself is listed too.
    pub(in crate::hir_passes) fn values_named_by<'e>(
        &self,
        value: &'e HirExpr,
    ) -> Vec<&'e HirExpr> {
        let mut named = value.value_leaves_through_casts();
        let mut read = 0;
        while let Some(leaf) = named.get(read).copied() {
            read += 1;
            for argument in self.arguments_named_by(leaf) {
                named.extend(argument.value_leaves_through_casts());
            }
        }
        named
    }

    /// The fields read whole among [`Self::values_named_by`].
    pub(in crate::hir_passes) fn fields_named_by(&self, value: &HirExpr) -> Vec<FieldSlot> {
        self.values_named_by(value)
            .into_iter()
            .filter_map(HirExpr::whole_field_key)
            .collect()
    }

    /// Every value whose release takes `value` with it: the holders `value` is read
    /// out of, and behind a call that may hand an argument back, that argument and
    /// its own holders. A number and a counted handle live on without them.
    ///
    /// ```text
    ///  s.head.next           inside  s.head, s
    ///  child(s.head).next    inside  child(..), s.head, s
    /// ```
    pub(in crate::hir_passes) fn values_enclosing<'e>(
        &self,
        value: &'e HirExpr,
    ) -> Vec<&'e HirExpr> {
        let mut enclosing = Vec::new();
        let mut inside = self.values_named_by(value);
        inside.retain(|named| {
            !self.facts.names_no_storage(&named.ty) && !named.ty.is_counted_handle()
        });
        while let Some(held) = inside.pop() {
            for holder in held.enclosing_values() {
                let named = self.values_named_by(holder);
                inside.extend(named.iter().filter(|&&named| !ptr::eq(named, holder)));
                enclosing.extend(named);
            }
        }
        enclosing
    }

    /// The locals whose release may take `value` with it: those it may name, and
    /// those it is read out of.
    pub(in crate::hir_passes) fn locals_releasing(&self, value: &HirExpr) -> Vec<LocalId> {
        self.values_named_by(value)
            .into_iter()
            .chain(self.values_enclosing(value))
            .filter_map(HirExpr::stored_local)
            .collect()
    }

    /// The local a binding initialised by `init` names a second time: `init`
    /// itself, or the one argument a call's result may name.
    ///
    /// A result that may name several arguments is no single local's second
    /// name; [`Self::arguments_named_by`] is the reader that withholds them all.
    pub(in crate::hir_passes) fn local_named_by(&self, init: &HirExpr) -> Option<LocalId> {
        if let Some(local) = init.peel_to_local() {
            return Some(local);
        }
        match self.arguments_named_by(init).as_slice() {
            [argument] => argument.peel_to_local(),
            _ => None,
        }
    }

    /// The locals among [`Self::values_named_by`]: every name whose storage
    /// `value` may be.
    pub(in crate::hir_passes) fn locals_named_by(&self, value: &HirExpr) -> Vec<LocalId> {
        self.values_named_by(value)
            .into_iter()
            .filter_map(HirExpr::stored_local)
            .collect()
    }

    /// The locals whose storage `value` may name or lie in: those of
    /// [`Self::locals_named_by`], and those a value read out of a field or a slot
    /// is reached through, since they release it.
    pub(in crate::hir_passes) fn locals_reached_by(&self, value: &HirExpr) -> Vec<LocalId> {
        self.values_named_by(value)
            .into_iter()
            .filter(|named| !self.facts.names_no_storage(&named.ty))
            .flat_map(|named| self.locals_at_the_root_of(named))
            .collect()
    }

    /// The local `place` is read out of, or those the value its chain starts on is
    /// reached through: `{ t = h.node; t }.leaf` is read out of `t`.
    fn locals_at_the_root_of(&self, place: &HirExpr) -> Vec<LocalId> {
        let root = place.place_steps().into_root();
        match root.reads_local() {
            Some(local) => vec![local],
            None if ptr::eq(root, place) => Vec::new(),
            None => self.locals_reached_by(root),
        }
    }

    /// The local `value` is: the local itself ([`HirExpr::stored_local`]), or
    /// the one argument a call returns exactly ([`ResultAlias::Input`]). A store
    /// of it gives the target that local's value, so the two names join one set.
    ///
    /// A result that may name one argument or another is not the argument:
    /// joining it would free the argument through the target.
    pub(in crate::hir_passes) fn local_that_is(&self, value: &HirExpr) -> Option<LocalId> {
        if let Some(local) = value.stored_local() {
            return Some(local);
        }
        let result = value.produced_by_call()?;
        match self.facts.result_alias(&result.call.target) {
            ResultAlias::Input { .. } => {}
            ResultAlias::NoInput | ResultAlias::AnyInput | ResultAlias::Unread => return None,
        }
        match self.arguments_named_by(value).as_slice() {
            [argument] => argument.peel_to_local(),
            _ => None,
        }
    }

    /// `true` when the callee keeps argument `i` past the call
    /// ([`OwnershipFacts::retains_arg`]).
    pub(in crate::hir_passes) fn retains_arg(&self, target: &HirCallTarget, i: usize) -> bool {
        self.facts.retains_arg(target, i)
    }

    /// `true` when a buffer of type `buffer`, passed at `position` of a call to
    /// `target`, is lent: its slots hold values
    /// ([`OwnershipFacts::slots_hold_values`]) and the parameter is proven not
    /// to keep it. The one lend row both element proofs read
    /// (`elements::elem_disqualifier`, `elements::reclaim_proof`), so the two
    /// cannot conclude differently about the same buffer.
    ///
    /// A struct leaves a slot only as a copy the callee wrote out, or as a value
    /// nothing proves fresh and which its receiver therefore does not release:
    /// the slots are still the buffer's alone when the call returns. An object
    /// slot is a pointer the callee can park, which its type does not tell: the
    /// body does (`elements::lent_array_params`).
    pub(in crate::hir_passes) fn lends_buffer_of(
        &self,
        buffer: &HirType,
        target: &HirCallTarget,
        position: usize,
    ) -> bool {
        self.facts.slots_hold_values(buffer) && !self.retains_arg(target, position)
    }
}
