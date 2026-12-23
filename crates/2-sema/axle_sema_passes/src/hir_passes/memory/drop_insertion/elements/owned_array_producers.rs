//! Callees whose every return is a fresh array whose live slots nobody else
//! owns.
//!
//! # Pipeline role
//!
//! Two readers ask it. `elem_ownership` accepts a buffer a call hands back as a
//! candidate for the per-slot walk — the callee proved the slots are the
//! caller's, so their teardown here is their only release. `exit_retention`
//! prunes the operands of such a call at an exit: a fresh array built over
//! objects nobody else holds can name none of the storage those operands own.
//!
//! # Which functions are asked
//!
//! Every function returning a `T[]` of class objects, whether or not `T` has a
//! destructor ([`AskedOf::ObjectArrays`]). The verdict is about what the result
//! can *name*, and a result built over fresh objects names no operand's storage
//! either way; only the first reader, a candidate for the per-slot walk, also
//! needs a teardown to run, and it asks that of the binding itself.
//!
//! # Why the verdict is per callee and not per call
//!
//! A call site cannot see what the callee filled its slots with. The callee's
//! own element-ownership proof can: `sole_object_owners` already refuses a
//! buffer whose objects a second name reaches, and its candidate rule refuses
//! anything that did not allocate the buffer here. A return that hands back one
//! of those buffers — or a direct allocation, whose unset slots are null — leaves
//! the caller their sole owner.
//!
//! Which way it errs: towards refusing, so towards leaking. A callee that builds
//! its result from an operand, parks it anywhere, or fills a slot with a
//! projection is not in the set.

use std::collections::HashSet;

use axle_hir_core::ids::TypeId;

use axle_hir::expr::{HirCallTarget, StorageOrigin};
use axle_hir::program::{HirFunction, HirProgram, HirTypeDef};

use axle_sema_facts::ownership::reclaim::clean_move_in_locals;
use axle_sema_facts::ownership::retention::OwnershipFacts;
use axle_sema_kernel::dataflow::iterate_to_fixpoint;

use crate::hir_analyses::memory::launch_result::{AwaitedValues, ResultProofs};
use crate::hir_passes::memory::drop_insertion::elements::elem_ownership::{AskedOf, ElementFacts};
use crate::hir_passes::memory::drop_insertion::program::callee_returns::TraitDispatch;
use crate::hir_passes::memory::drop_insertion::program::returns_fresh::ReturnedStorage;

/// The program-level tables the verdict reads.
#[derive(Clone, Copy)]
pub(in super::super) struct OwnedArrayInputs<'a> {
    pub(in super::super) facts: &'a OwnershipFacts,
    pub(in super::super) returns_fresh: &'a [ReturnedStorage],
    pub(in super::super) trait_dispatch: &'a TraitDispatch,
    pub(in super::super) has_dtor: &'a HashSet<TypeId>,
    pub(in super::super) traits: &'a HashSet<TypeId>,
    pub(in super::super) types: &'a [(TypeId, HirTypeDef)],
    /// Every stdlib class whose value is a registry index — see
    /// [`axle_hir::program::HirProgram::stdlib_handle_classes`].
    pub(in super::super) handle_classes: &'a HashSet<TypeId>,
    pub(in super::super) results: ResultProofs<'a>,
}

/// `verdicts[fid.0]` is `true` when every return path of that function hands
/// back a fresh array whose live slots are the caller's alone.
#[derive(Default)]
pub(in super::super) struct OwnedArrayProducers {
    verdicts: Vec<bool>,
}

#[cfg(test)]
impl OwnedArrayProducers {
    /// A table naming exactly `callees`: the exit rule's tests stage a proven
    /// producer without re-deriving the verdict here.
    pub(in super::super) fn with_proven(callees: &[u32]) -> Self {
        let count = callees
            .iter()
            .copied()
            .max()
            .map_or(0, |id| id as usize + 1);
        let mut verdicts = vec![false; count];
        for id in callees {
            verdicts[*id as usize] = true;
        }
        Self { verdicts }
    }
}

impl OwnedArrayProducers {
    /// The verdict for every function, as a monotone fixpoint: a chained
    /// producer (`return make(n)`) is proven once its callee is.
    pub(in super::super) fn compute(program: &HirProgram, inputs: OwnedArrayInputs<'_>) -> Self {
        let verdicts = vec![false; program.functions.len()];
        let rounds = u32::try_from(program.functions.len()).unwrap_or(u32::MAX);
        let widened = iterate_to_fixpoint(verdicts, rounds.saturating_add(1), |verdicts| {
            program
                .functions
                .iter()
                .zip(verdicts)
                .map(|(f, &proven)| proven || hands_back_owned_array(f, &inputs, verdicts))
                .collect()
        });
        Self {
            verdicts: widened.widened(),
        }
    }

    /// The verdict of every function, indexed by `FunctionId.0`.
    pub(in super::super) fn verdicts(&self) -> &[bool] {
        &self.verdicts
    }

    /// `true` when `target` resolves to a callee in the set.
    pub(in super::super) fn call_returns(
        &self,
        target: &HirCallTarget,
        facts: &OwnershipFacts,
    ) -> bool {
        call_returns(self.verdicts(), target, facts)
    }
}

/// [`OwnedArrayProducers::call_returns`] for a borrow of the verdict slice —
/// the form a pass that is *computing* the table can ask.
pub(in super::super) fn call_returns(
    verdicts: &[bool],
    target: &HirCallTarget,
    facts: &OwnershipFacts,
) -> bool {
    facts
        .resolve(target)
        .is_some_and(|fid| verdicts.get(fid as usize).copied().unwrap_or(false))
}

/// Every return path of `f` hands back a buffer `sole_object_owners` proved, a
/// direct allocation, or a call to a proven producer.
fn hands_back_owned_array(
    f: &HirFunction,
    inputs: &OwnedArrayInputs<'_>,
    verdicts: &[bool],
) -> bool {
    if !f.reads_as_written() {
        return false;
    }
    let awaited = AwaitedValues::of(f, inputs.results);
    let clean_temps = clean_move_in_locals(f, inputs.facts);
    let element_facts = ElementFacts {
        facts: inputs.facts,
        returns_fresh: inputs.returns_fresh,
        trait_dispatch: inputs.trait_dispatch,
        has_dtor: inputs.has_dtor,
        traits: inputs.traits,
        awaited: &awaited,
        owned_arrays: verdicts,
        types: inputs.types,
        handle_classes: inputs.handle_classes,
        clean_temps: &clean_temps,
        asked_of: AskedOf::ObjectArrays,
    };
    if !element_facts.asked_about(&f.return_type) {
        return false;
    }
    let sole = element_facts.sole_object_owners_handed_over(f);
    f.returns_every(|value| {
        let value = value.peel_transparent();
        element_facts.allocates_fresh_buffer(value)
            || match value.storage_origin() {
                StorageOrigin::LocalRead(id) => sole.contains(&id),
                StorageOrigin::Call(call) => call_returns(verdicts, &call.target, inputs.facts),
                _ => false,
            }
    })
}
