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

use axle_hir_core::ids::{FunctionId, TypeId};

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

/// The functions whose every return path hands back a fresh array whose live
/// slots are the caller's alone.
#[derive(Clone, Default, PartialEq, Eq)]
pub(in super::super) struct OwnedArrayProducers {
    functions: HashSet<FunctionId>,
}

#[cfg(test)]
impl OwnedArrayProducers {
    /// A table naming exactly `callees`: the exit rule's tests stage a proven
    /// producer without re-deriving the verdict here.
    pub(in super::super) fn with_proven(callees: &[u32]) -> Self {
        Self {
            functions: callees.iter().copied().map(FunctionId::new).collect(),
        }
    }
}

impl OwnedArrayProducers {
    /// The producers of `program`, as a monotone fixpoint: a chained one
    /// (`return make(n)`) is proven once its callee is.
    pub(in super::super) fn compute(program: &HirProgram, inputs: OwnedArrayInputs<'_>) -> Self {
        let rounds = u32::try_from(program.functions.len()).unwrap_or(u32::MAX);
        iterate_to_fixpoint(Self::default(), rounds.saturating_add(1), |proven| Self {
            functions: program
                .functions
                .iter()
                .filter(|f| proven.contains(f.id) || hands_back_owned_array(f, &inputs, proven))
                .map(|f| f.id)
                .collect(),
        })
        .widened()
    }

    /// `true` when `function` is one of them.
    pub(super) fn contains(&self, function: FunctionId) -> bool {
        self.functions.contains(&function)
    }

    /// `true` when `target` resolves to one of them.
    pub(in super::super) fn call_returns(
        &self,
        target: &HirCallTarget,
        facts: &OwnershipFacts,
    ) -> bool {
        facts
            .resolve(target)
            .is_some_and(|fid| self.contains(FunctionId::new(fid)))
    }
}

/// Every return path of `f` hands back a buffer `sole_object_owners` proved, a
/// direct allocation, or what a proven producer returned.
fn hands_back_owned_array(
    f: &HirFunction,
    inputs: &OwnedArrayInputs<'_>,
    proven: &OwnedArrayProducers,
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
        owned_arrays: proven,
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
            || element_facts.is_returned_by_a_producer(value)
            || matches!(value.storage_origin(), StorageOrigin::LocalRead(id) if sole.contains(&id))
    })
}
