//! Scratch fixtures the pass's unit tests are built from.
//!
//! A [`Walker`] borrows half a dozen tables, so a test cannot own one — it has
//! to be handed one inside a closure that outlives them. That construction is
//! here rather than inside whichever test module needed it first: two modules
//! now build walkers, and two copies of a fixture that seeds a pass's state is
//! two models of that state, which drift the way any duplicated fact does.

use std::collections::{HashMap, HashSet};

use axle_diagnostics::Span;
use axle_hir::{HirExpr, HirExprKind, LocalId, NodeIdAllocator};
use axle_hir::{HirNodeId, HirType};
use axle_hir_facts::ownership::retention::OwnershipFacts;
use axle_sema_kernel::ownership::ReleaseLedger;

use super::returns_fresh::ReturnedStorage;
use super::{ScopeSerial, Walker};
use crate::error::SemanticError;
use crate::hir_passes::drop_insertion::ClosureEnvDrop;
use crate::hir_passes::LocalMinter;

/// Build a bare walker over owned scratch state, hand it to `body`, and
/// return whatever diagnostics it recorded. The walker borrows half a
/// dozen tables, so they have to outlive it — which a closure gives and a
/// returned walker could not.
pub(super) fn with_walker(body: impl FnOnce(&mut Walker<'_>)) -> Vec<SemanticError> {
    let mut ids = NodeIdAllocator::new(0);
    let mut errors = Vec::new();
    let destructors = HashSet::new();
    let owning_enums = HashSet::new();
    let struct_values = HashSet::new();
    let facts = OwnershipFacts::from_tables(Vec::new(), Vec::new());
    let returns_owned_fresh: Vec<ReturnedStorage> = Vec::new();
    let returns_owned_closure: Vec<Option<ClosureEnvDrop>> = Vec::new();
    let mut unwind_stamps = HashMap::new();
    let handle_teardowns: HashMap<axle_hir::TypeId, axle_hir::FunctionId> = HashMap::new();
    let native_fns: HashSet<u32> = HashSet::new();
    let opaque_returns: HashSet<u32> = HashSet::new();
    let mut walker = Walker {
        self_param: None,
        next_scope_serial: ScopeSerial(0),
        adopted_params: HashSet::new(),
        ids: &mut ids,
        scopes: Vec::new(),
        local_tys: HashMap::new(),
        errors: &mut errors,
        fn_span: Span::new(0, 1),
        loop_scope_depth: Vec::new(),
        decl_scope: HashMap::new(),
        handed_on: HashSet::new(),
        field_aliases: HashMap::new(),
        handle_teardowns: &handle_teardowns,
        destructors: &destructors,
        rebound_locals: HashSet::new(),
        dtor_elided_containers: HashSet::new(),
        minter: LocalMinter::from_seed(0),
        releases: ReleaseLedger::new(),
        owning_enums: &owning_enums,
        struct_values: &struct_values,
        sole_use_temps: Default::default(),
        facts: &facts,
        returns_owned_fresh: &returns_owned_fresh,
        returns_owned_closure: &returns_owned_closure,
        native_fns: &native_fns,
        opaque_returns: &opaque_returns,
        unwind_stamps: &mut unwind_stamps,
        reclaim_locals: HashSet::new(),
        reclaim_flow_sites: HashSet::new(),
        sole_object_owners: HashSet::new(),
    };
    body(&mut walker);
    drop(walker);
    errors
}

/// A `Local` operand, the shape a `free(a)` carries.
pub(super) fn local_operand(slot: u32) -> HirExpr {
    HirExpr::new(
        HirNodeId::new(slot),
        Span::new(0, 1),
        HirType::HeapOwned(Box::new(HirType::I8)),
        HirExprKind::Local(LocalId::new(slot)),
    )
}
