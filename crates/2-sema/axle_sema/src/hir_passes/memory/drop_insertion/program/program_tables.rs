//! The read-only, program-level lookup tables every per-function rewrite shares.
//!
//! No single body can answer these for itself — the destructor registry, callee
//! argument ownership, which functions return a fresh owned object, which fields
//! are single-owner — so [`driver::run`] computes them once under a shared
//! borrow of the program and hands each body a [`ProgramTables`] of references.
//!
//! Entry: every table is frozen before the first body is rewritten. Exit: a
//! `Copy` bundle of borrows, so building one walker per function costs no clone.

use std::collections::{HashMap, HashSet};

use axle_hir::{FunctionId, HirTypeDef, TypeId};

use super::callee_returns::TraitDispatch;
use super::closure_env::ClosureEnvDrop;
use super::returns_fresh::ReturnedStorage;
use crate::hir_analyses::memory::launch_result::ResultProofs;
use crate::hir_passes::memory::drop_insertion::elements::element_reclaim::FieldElementOwners;
use crate::hir_passes::memory::drop_insertion::elements::owned_array_producers::OwnedArrayProducers;
use crate::hir_passes::memory::drop_insertion::fields::field_plan::FieldPlan;
use crate::hir_passes::memory::drop_insertion::unwind::unwind_reach::Raised;
use crate::hir_passes::memory::drop_insertion::walk::exit_retention::ExitRetention;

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
    /// Every `TypeId` that names a struct — see `walk::walker::Walker::struct_values`.
    pub(in super::super) struct_values: &'a HashSet<TypeId>,
    /// Every `TypeId` that names a trait — see `walk::walker::Walker::trait_ids`.
    pub(in super::super) trait_ids: &'a HashSet<TypeId>,
    /// Every stdlib class whose value is a registry index — an array slot of one
    /// holds a number, never an allocation to free.
    pub(in super::super) handle_classes: &'a HashSet<TypeId>,
    /// The callee conventions and the two producer sets an exit is pruned by —
    /// the one place these three tables are bundled, read by every body.
    pub(in super::super) exit_retention: ExitRetention<'a>,
    /// The bodies a call through a trait-typed receiver may run — what makes a
    /// trait call's freshness verdict a join over its implementers.
    pub(in super::super) trait_dispatch: &'a TraitDispatch,
    /// The callees whose returned array's live slots they proved the caller
    /// owns. Read by the element proof (a call-initialised buffer becomes a
    /// candidate) and by the exit's third producer fact.
    pub(in super::super) owned_arrays: &'a OwnedArrayProducers,
    pub(in super::super) returns_owned_fresh: &'a [ReturnedStorage],
    /// `returns_owned_closure[fid.0]` — see `program::closure_env::compute_returns_owned_closure`.
    pub(in super::super) returns_owned_closure: &'a [Option<ClosureEnvDrop>],
    /// `FunctionId.0` of every function with no body in this compilation.
    pub(in super::super) native_fns: &'a HashSet<u32>,
    /// `FunctionId.0` of every method that answers a handle's registry index
    /// as a bare `i64` — read by `ledger::withheld::withheld_by_name`.
    pub(in super::super) raw_index_fns: &'a HashSet<u32>,
    /// What a call to each function can raise, by `FunctionId.0`
    /// (`unwind::unwind_reach::Raised`).
    pub(in super::super) declared_throws: &'a [Raised],
    /// The program's type table, for the `base` chain that says which `catch`
    /// clause receives which raised class (`unwind::unwind_reach`).
    pub(in super::super) types: &'a [(TypeId, HirTypeDef)],
    /// `FunctionId.0` of every stdlib method whose body hands back a receiver
    /// field ([`axle_hir::HirProgram::stdlib_opaque_returns`]).
    pub(in super::super) opaque_returns: &'a HashSet<u32>,
    /// Per handle-class `TypeId` → its native `close` teardown `FunctionId`
    /// ([`axle_hir::HirProgram::stdlib_handle_teardowns`]). Gates the scope-exit
    /// `CloseStdlibHandle` a handle local receives.
    pub(in super::super) handle_teardowns: &'a HashMap<TypeId, FunctionId>,
    /// What decides whether an awaited value is the awaiter's — see
    /// `walk::walker::Walker::awaited`.
    pub(in super::super) results: ResultProofs<'a>,
}

impl ProgramTables<'_> {
    /// The struct types that carry a teardown. Such a local is reclaimable too:
    /// the local is the storage, so a re-assignment overwrites its fields and
    /// what they held loses its last name at that store.
    pub(in super::super) fn value_destructors(&self) -> HashSet<TypeId> {
        self.struct_values
            .intersection(self.destructors)
            .copied()
            .collect()
    }
}
