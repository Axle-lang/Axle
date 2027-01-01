//! The two sets of array places an element store may release: one per body, one
//! per program.
//!
//! Entry: a body (a local array) or the whole program (a `T[]` field), plus the
//! destructor registry and the callee facts the driver already holds. Exit: the
//! array places whose slots are written, never read — the evidence
//! `walk/element_store.rs` needs before it may release the object a store
//! displaces.
//!
//! | Question | Where |
//! |---|---|
//! | Which fields are asked about? | `candidate_fields.rs` |
//! | Which appearances refuse a place? | `reclaim_proof.rs`, `reclaim_lends.rs`: one walk for both sets |
//! | How is a body walked? | `scanned_body.rs` |
//! | May a body lose an object it still reads? | `element_losses.rs` |
//!
//! The teardown proof (`elem_disqualifier.rs`) is a separate walk that shares what a slot
//! may take over (`slot_values.rs`), the lend row and the list of kinds without a row.
//!
//! # Why two sets
//!
//! A local array is written and read inside one body, so its proof is the
//! body's. A field is written in one function and could be read in another, so
//! no per-body walk can answer it: `FieldElementOwners` runs over every user
//! function and a single refused appearance keeps the field out.
//!
//! # Why this is stronger than the teardown proof
//!
//! `elements/elem_ownership.rs` answers at scope exit, when every read of a slot
//! has already happened and an alias parked in a local (`let k = arr[i]`) is
//! harmless. A release at the **store** runs mid-scope, and anything that still
//! names the displaced object would dangle from that statement on. Hence the
//! stricter rows — and the same direction on doubt: a refused place keeps the
//! teardown walk and leaks what a store overwrites, never a second release.
//!
//! A **field** place is keyed by the class that declares it, so one key names one
//! field: a subclass reads the same key for what it inherits.

use std::collections::HashSet;

use axle_hir_core::ids::{LocalId, TypeId};
use axle_hir_core::positions::FieldIndex;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::{FieldSlot, HirFunctionKind, LocalRole, ReturnedStorage};

use axle_hir::program::{HirFunction, HirProgram};

use axle_sema_facts::ownership::clean_move_ins::CleanMoveIns;
use axle_sema_facts::ownership::retention::OwnershipFacts;
use axle_sema_facts::ownership::sole_use_params::SoleUseParams;
use axle_sema_facts::place::escape::{trivial_struct_types, FrameEscapes, FrameFacts};

use crate::hir_passes::memory::caller_reach::{FieldWriters, ViewLife};
use crate::hir_passes::memory::drop_insertion::program::callee_returns::{
    CalleeReturns, TraitDispatch,
};

use super::candidate_fields::candidate_fields;
use super::lent_array_params::LentArrayParams;
use super::owned_array_producers::OwnedArrayProducers;
use super::reclaim_proof::Place;
use super::scanned_body::ScannedBody;

/// What a field's element proof reads about the program, every table derived
/// by its caller.
#[derive(Clone, Copy)]
pub(in super::super) struct ElementProofInputs<'a> {
    pub(in super::super) program: &'a HirProgram,
    pub(in super::super) ownership: &'a OwnershipFacts,
    pub(in super::super) returns_fresh: &'a [ReturnedStorage],
    pub(in super::super) dispatch: &'a TraitDispatch,
    pub(in super::super) owned_arrays: &'a OwnedArrayProducers,
    pub(in super::super) lent_arrays: &'a LentArrayParams,
    pub(in super::super) clean_move_ins: &'a CleanMoveIns,
    pub(in super::super) writers: &'a FieldWriters,
}

/// The `T[]` fields of the program that are the only holders of the objects in their
/// slots.
#[derive(Default)]
pub(in super::super) struct FieldElementOwners {
    owners: HashSet<FieldSlot>,
}

impl FieldElementOwners {
    /// The fields of the program that may release an object a store takes out of a slot.
    pub(in super::super) fn of(inputs: ElementProofInputs, destructors: &HashSet<TypeId>) -> Self {
        Self::among(inputs, &candidate_fields(inputs.program, destructors))
    }

    /// The subset of `fields` whose objects no body moves out of their slots.
    ///
    /// Also asked of a displaced **buffer**, released where the author may already have
    /// moved each object into another one (`bigger[i] = old[i]`). No pass tracks a move
    /// at element granularity, so releasing the displaced slots would free an object the
    /// new buffer owns.
    pub(in super::super) fn among(inputs: ElementProofInputs, fields: &HashSet<FieldSlot>) -> Self {
        if fields.is_empty() {
            return Self::default();
        }
        let candidates: HashSet<Place> = fields.iter().copied().map(Place::Field).collect();
        let rejected = inputs.places_refused_among(&candidates);
        let is_kept = |slot: &FieldSlot| !rejected.contains(&Place::Field(*slot));
        Self {
            owners: fields.iter().copied().filter(is_kept).collect(),
        }
    }

    /// `true` when a store into `origin`'s field `index` may release the object
    /// it displaces.
    pub(in super::super) fn owns_field(&self, origin: TypeId, index: FieldIndex) -> bool {
        self.owners.contains(&FieldSlot { origin, index })
    }
}

impl<'a> ElementProofInputs<'a> {
    /// The places of `candidates` some body of the program moves an object out of.
    fn places_refused_among(self, candidates: &HashSet<Place>) -> HashSet<Place> {
        let trivial = trivial_struct_types(self.program);
        let mut life = ViewLife::of(self.writers, self.program, self.ownership);
        let mut refused = HashSet::new();
        for function in self.program.iter_runnable_functions() {
            if !reads_fields_by_design(function) {
                refused.extend(self.refused_in(function, candidates, &trivial, &mut life));
            }
        }
        refused
    }

    /// The places of `candidates` the body of `function` refuses. `trivial` are the structs
    /// that hold nothing to release.
    fn refused_in(
        self,
        function: &HirFunction,
        candidates: &HashSet<Place>,
        trivial: &HashSet<TypeId>,
        life: &mut ViewLife,
    ) -> Vec<Place> {
        let facts = self.ownership;
        let frame = FrameFacts {
            is_trivial_struct: &|ty| matches!(ty, HirType::User(id) if trivial.contains(id)),
            owns_nothing: &|ty| facts.is_inert_value(ty),
            retains_arg: &|target, index| facts.retains_arg_or_frames_it(target, index),
        };
        let body = ScannedBody {
            function,
            candidates,
            callees: self.callees(),
            owned_arrays: self.owned_arrays,
            lent_arrays: self.lent_arrays,
            clean_temps: self.clean_move_ins.in_body(function),
            own_params: &SoleUseParams::owned(function),
            escapes: &FrameEscapes::of(function, &frame),
            walked_arrays: function.locals_in_role(LocalRole::WalkedArray),
        };
        body.scan().places_refused_by(function.id, life)
    }

    fn callees(self) -> CalleeReturns<'a> {
        CalleeReturns {
            facts: self.ownership,
            proven: self.returns_fresh,
            dispatch: self.dispatch,
        }
    }
}

/// `true` for a destructor or a carried generic body: it leaves no name a store of the
/// program could dangle, so it refuses no place.
fn reads_fields_by_design(function: &HirFunction) -> bool {
    matches!(function.kind, HirFunctionKind::Destructor { .. }) || function.carried_body
}

/// What a local array's element proof reads besides the body.
#[derive(Clone, Copy)]
pub(in super::super) struct LocalProofInputs<'a> {
    pub(in super::super) callees: CalleeReturns<'a>,
    /// The callees that keep no object of an array they borrow.
    pub(in super::super) lent_arrays: &'a LentArrayParams,
    /// The locals a slot may take over, each given one new value.
    pub(in super::super) clean_temps: &'a HashSet<LocalId>,
}

/// The local array bindings of one body whose element slots are written, never
/// read — the per-function half of [`FieldElementOwners`].
#[derive(Default)]
pub(in super::super) struct LocalElementOwners {
    owners: HashSet<LocalId>,
}

impl LocalElementOwners {
    /// The subset of `seeds` (the bindings the teardown proof already cleared)
    /// that also clears the stricter reclaim rows.
    ///
    /// The rows only ever refuse a seed, so a body the teardown proof cleared
    /// nothing in is not walked.
    pub(in super::super) fn of(
        function: &HirFunction,
        seeds: &HashSet<LocalId>,
        inputs: LocalProofInputs<'_>,
    ) -> Self {
        if seeds.is_empty() {
            return Self::default();
        }
        let LocalProofInputs {
            callees,
            lent_arrays,
            clean_temps,
        } = inputs;
        // No type is looked into: more names are read as leaving the frame, which refuses more.
        let frame = FrameFacts {
            is_trivial_struct: &|_| false,
            owns_nothing: &|_| false,
            retains_arg: &|target, index| callees.facts.retains_arg_or_frames_it(target, index),
        };
        let body = ScannedBody {
            function,
            candidates: &seeds.iter().copied().map(Place::Local).collect(),
            callees,
            // Only a store over a whole field reads them.
            owned_arrays: &OwnedArrayProducers::default(),
            lent_arrays,
            clean_temps,
            own_params: &SoleUseParams::owned(function),
            escapes: &FrameEscapes::of(function, &frame),
            // A local walked by a loop is refused, as any second name of its array is.
            walked_arrays: HashSet::new(),
        };
        let refused = body.scan().places_refused_in_its_own_body();
        let is_kept = |local: &LocalId| !refused.contains(&Place::Local(*local));
        Self {
            owners: seeds.iter().copied().filter(is_kept).collect(),
        }
    }

    /// `true` when a store into an element of `local` may release the object it
    /// displaces.
    pub(in super::super) fn owns(&self, local: LocalId) -> bool {
        self.owners.contains(&local)
    }
}
