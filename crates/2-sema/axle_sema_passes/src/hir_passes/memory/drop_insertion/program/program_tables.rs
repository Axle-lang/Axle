//! The read-only, program-level lookup tables every per-function rewrite shares.
//!
//! No single body can answer these for itself — the destructor registry, callee
//! argument ownership, which functions return a fresh owned object, which
//! fields are single-owner — so [`driver::run`](super::super::run) computes
//! them once under a shared borrow of the program and hands each body a
//! [`ProgramTables`] of references.
//!
//! The readings built from several tables at once — how a call's arguments
//! leave, what a callee's result hands over, which locals a body moves out —
//! are methods here, so the walker and the unit tests that read them build each
//! one the same way.
//!
//! Entry: every table is frozen before the first body is rewritten. Exit: a
//! `Copy` bundle of borrows, so building one walker per function costs no clone.

use std::collections::{HashMap, HashSet};

use axle_hir_core::ids::{FunctionId, LocalId, TypeId};
use axle_hir_core::ty::{ArraySize, HirType};
use axle_hir_core::verdict::{
    ArrayElementCleanup, ElementOwnership, ReturnedStorage, SlotOwnership,
};

use axle_hir::expr::HirExpr;
use axle_hir::program::{HirFunction, HirTypeDef};

use super::callee_returns::{CalleeReturns, TraitDispatch};
use super::closure_env::{ClosureReturns, HandedEnvironment};
use crate::hir_analyses::memory::launch_result::ResultProofs;
use crate::hir_passes::memory::drop_insertion::bindings::call_moves::CallMoves;
use crate::hir_passes::memory::drop_insertion::bindings::departure_doors::DepartureDoors;
use crate::hir_passes::memory::drop_insertion::bindings::moved_out::{
    self, MoveSources, MovedLocals,
};
use crate::hir_passes::memory::drop_insertion::bindings::reclaimable_ty::ReclaimableTypes;
use crate::hir_passes::memory::drop_insertion::bindings::sole_use_temps::SoleUseTemps;
use crate::hir_passes::memory::drop_insertion::bindings::value_positions::PositionFacts;
use crate::hir_passes::memory::drop_insertion::elements::body_values::BodyValues;
use crate::hir_passes::memory::drop_insertion::elements::elem_ownership::ElementFacts;
use crate::hir_passes::memory::drop_insertion::elements::element_reclaim::FieldElementOwners;
use crate::hir_passes::memory::drop_insertion::elements::lent_array_params::LentArrayParams;
use crate::hir_passes::memory::drop_insertion::elements::owned_array_producers::OwnedArrayProducers;
use crate::hir_passes::memory::drop_insertion::elements::slot_shapes::AskedOf;
use crate::hir_passes::memory::drop_insertion::fields::field_plan::FieldPlan;
use crate::hir_passes::memory::drop_insertion::unwind::unwind_reach::Raised;
use crate::hir_passes::memory::drop_insertion::walk::exit_retention::ExitRetention;
use crate::hir_passes::memory::slot_tables::SlotTables;

/// The tables every per-function rewrite reads: the destructor registry,
/// per-callee parameter ownership and method dispatch (the move/borrow-aware
/// `moved_out`), the `returns_owned_fresh` set (`Call`-init owned-object
/// teardown) and what an exit retains.
#[derive(Clone, Copy)]
pub(in super::super) struct ProgramTables<'a> {
    /// The fields whose displaced values may be released before a store.
    pub(in super::super) field_plan: &'a FieldPlan,
    /// The fields whose displaced **element** may be released at an element
    /// store, and by the same proof.
    pub(in super::super) element_fields: &'a FieldElementOwners,
    pub(in super::super) destructors: &'a HashSet<TypeId>,
    pub(in super::super) owning_enums: &'a HashSet<TypeId>,
    /// Every `TypeId` that names a struct.
    pub(in super::super) struct_values: &'a HashSet<TypeId>,
    /// The structs that carry a teardown.
    pub(in super::super) value_destructors: &'a HashSet<TypeId>,
    /// Every `TypeId` that names a trait.
    pub(in super::super) trait_ids: &'a HashSet<TypeId>,
    /// Every stdlib class whose value is a registry index — an array slot of one
    /// holds a number, never an allocation to free.
    pub(in super::super) handle_classes: &'a HashSet<TypeId>,
    /// The callee conventions and the two producer sets an exit is pruned by —
    /// the one place these three tables are bundled, read by every body.
    pub(in super::super) exit_retention: ExitRetention<'a>,
    /// The bodies a call through a trait-typed receiver may run — what makes a
    /// trait call's freshness verdict a join over its declarers.
    pub(in super::super) trait_dispatch: &'a TraitDispatch,
    /// The callees whose returned array's live slots they proved the caller
    /// owns. Read by the element proof (a call-initialised buffer becomes a
    /// candidate) and by the exit's third producer fact.
    pub(in super::super) owned_arrays: &'a OwnedArrayProducers,
    /// The borrowed array parameters whose body leaves every object to the caller. Read by
    /// the element proof, for an array lent to a call.
    pub(in super::super) lent_arrays: &'a LentArrayParams,
    pub(in super::super) returns_owned_fresh: &'a [ReturnedStorage],
    /// `returns_owned_closure[fid.index()]` — see
    /// `program::closure_env::compute_returns_owned_closure`.
    pub(in super::super) returns_owned_closure: &'a [HandedEnvironment],
    /// The functions with no body in this compilation.
    pub(in super::super) native_fns: &'a HashSet<FunctionId>,
    /// The methods that answer a handle's registry index
    /// as a bare `i64` — read by `ledger::withheld::withheld_by_name`.
    pub(in super::super) raw_index_fns: &'a HashSet<FunctionId>,
    /// What a call to each function can raise, by `FunctionId`
    /// (`unwind::unwind_reach::Raised`).
    pub(in super::super) declared_throws: &'a [Raised],
    /// The program's type table, for the `base` chain that says which `catch`
    /// clause receives which raised class (`unwind::unwind_reach`).
    pub(in super::super) types: &'a [(TypeId, HirTypeDef)],
    /// The stdlib functions whose result the call did not
    /// mint: a receiver field it hands back
    /// ([`axle_hir::program::HirProgram::stdlib_opaque_returns`]), or an argument whole
    /// ([`axle_hir::program::HirProgram::stdlib_returned_arguments`]).
    pub(in super::super) unminted_returns: &'a HashSet<FunctionId>,
    /// Per handle-class `TypeId` → its native `close` teardown `FunctionId`
    /// ([`axle_hir::program::HirProgram::stdlib_handle_teardowns`]). Gates the scope-exit
    /// `CloseStdlibHandle` a handle local receives.
    pub(in super::super) handle_teardowns: &'a HashMap<TypeId, FunctionId>,
    /// What decides whether an awaited value is the awaiter's.
    pub(in super::super) results: ResultProofs<'a>,
}

impl<'a> ProgramTables<'a> {
    /// Which arguments of a call leave the caller, under these tables.
    pub(in super::super) fn call_moves(&self) -> CallMoves<'a> {
        CallMoves {
            facts: self.exit_retention.facts,
            results: self.results,
            handle_classes: self.handle_teardowns,
        }
    }

    /// The doors a drop flag is planned and marked from, under these tables, in a body
    /// whose arrays took the objects of `placed_in_slots`.
    pub(in super::super) fn departure_doors<'b>(
        &self,
        placed_in_slots: Option<&'b HashSet<LocalId>>,
    ) -> DepartureDoors<'b>
    where
        'a: 'b,
    {
        DepartureDoors {
            calls: self.call_moves(),
            destructors: self.destructors,
            placed_in_slots,
        }
    }

    /// What a value's position is read against, under these tables.
    pub(in super::super) fn position_facts(&self) -> PositionFacts<'a> {
        PositionFacts {
            calls: self.call_moves(),
            results: self.callee_returns(),
        }
    }

    /// The temps of `f` a struct literal may take a value over from.
    pub(in super::super) fn sole_use_temps(&self, f: &HirFunction) -> SoleUseTemps<'a> {
        SoleUseTemps::of(f, self.exit_retention.facts, self.exit_retention.strings)
    }

    /// Which callees hand over a closure environment, under these tables.
    pub(in super::super) fn closure_returns(&self) -> ClosureReturns<'a> {
        ClosureReturns {
            facts: self.exit_retention.facts,
            environments: self.returns_owned_closure,
        }
    }

    /// The types a release of a local frees outright.
    pub(in super::super) fn reclaimable_types(&self) -> ReclaimableTypes<'a> {
        ReclaimableTypes {
            value_destructors: self.value_destructors,
            traits: self.trait_ids,
            owning_enums: self.owning_enums,
        }
    }

    /// What the slots of a declared array hold, under these tables.
    pub(in super::super) fn slots(&self) -> SlotTables<'a> {
        SlotTables {
            destructors: self.destructors,
            traits: self.trait_ids,
            types: self.types,
            handle_classes: self.handle_classes,
        }
    }

    /// Stamp each function that hands its caller an array with what the array's
    /// slots are owed.
    pub(in super::super) fn stamp_returned_arrays(&self, functions: &mut [HirFunction]) {
        // A function without a body was given no return path to prove it under.
        for f in functions.iter_mut().filter(|f| !f.is_native) {
            f.set_returned_array_cleanup(self.returned_array_cleanup(f));
        }
    }

    /// What the slots of the array `f` returns are owed by a caller left alone
    /// with it: the release of an awaited result, under the same two proofs.
    fn returned_array_cleanup(&self, f: &HirFunction) -> Option<ArrayElementCleanup> {
        let HirType::Array {
            size: ArraySize::Dynamic,
            elem,
        } = f.return_type.peel_nullable()
        else {
            return None;
        };
        if !self.results.callees.leaves_a_sole_owner(f.id) {
            return None;
        }
        let slots = match self.owned_arrays.contains(f.id) {
            true => SlotOwnership::Owned,
            false => SlotOwnership::Borrowed,
        };
        Some(
            self.slots()
                .cleanup_of(elem, ElementOwnership::of_every_slot(slots)),
        )
    }

    /// `true` for a value that lies in its binding's slot and owns storage
    /// through its fields or its payload.
    pub(in super::super) fn is_owning_value(&self, ty: &HirType) -> bool {
        self.is_owning_enum(ty)
            || matches!(ty, HirType::User(id) if self.value_destructors.contains(id))
    }

    /// `true` for an enum with a payload the value itself owns.
    pub(in super::super) fn is_owning_enum(&self, ty: &HirType) -> bool {
        matches!(ty, HirType::User(id) if self.owning_enums.contains(id))
    }

    /// The locals a name given `value` would be a second name of.
    ///
    /// Plain data names none: its copy cannot alias what is released. Neither does what a
    /// call hands its caller alone, which would keep a receiver alive for storage it
    /// never owned.
    pub(in super::super) fn locals_lent_to_a_name(&self, value: &HirExpr) -> HashSet<LocalId> {
        let is_plain_data = self.exit_retention.leaves_as_plain_data(value);
        match is_plain_data || self.callee_returns().hands_over_value(value) {
            true => HashSet::new(),
            false => self.exit_retention.locals_kept_by(value),
        }
    }

    /// The teardown proof over the arrays of one body: `values` and `clean_temps` are what
    /// that body says of its own names.
    pub(in super::super) fn teardown_proof<'b>(
        &self,
        values: &'b BodyValues<'a>,
        clean_temps: &'b HashSet<LocalId>,
    ) -> ElementFacts<'b, 'a>
    where
        'a: 'b,
    {
        ElementFacts {
            callees: self.callee_returns(),
            slots: self.slots(),
            values,
            owned_arrays: self.owned_arrays,
            lent_arrays: self.lent_arrays,
            clean_temps,
            asked_of: AskedOf::TeardownArrays,
        }
    }

    /// What a callee's result hands its caller, under these tables.
    pub(in super::super) fn callee_returns(&self) -> CalleeReturns<'a> {
        CalleeReturns {
            facts: self.exit_retention.facts,
            proven: self.returns_owned_fresh,
            dispatch: self.trait_dispatch,
        }
    }

    /// The locals `f` moves out of their scope by `doors`, `rebound_locals` being the
    /// ones its body writes after their declaration.
    pub(in super::super) fn moved_locals(
        &self,
        f: &HirFunction,
        rebound_locals: &HashSet<LocalId>,
        doors: DepartureDoors<'_>,
    ) -> MovedLocals {
        let sources = MoveSources {
            doors,
            results: self.callee_returns(),
        };
        moved_out::collect_moved_out(&f.body, sources, rebound_locals)
    }
}
