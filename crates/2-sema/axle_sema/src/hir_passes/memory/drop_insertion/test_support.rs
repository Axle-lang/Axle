//! Scratch fixtures the pass's unit tests are built from.
//!
//! A [`Walker`] borrows half a dozen tables, so a test cannot own one: the
//! tables have to outlive it. [`Fixture`] owns them, and every test module in
//! the pass builds its walker from one — a second copy of this construction is
//! a second model of the pass's state, and it drifts the way any duplicated
//! fact does.

use std::collections::{HashMap, HashSet};

use axle_diagnostics::Span;
use axle_hir::{
    FunctionId, HirExpr, HirExprKind, HirNodeId, HirProgram, HirType, LocalId, NodeIdAllocator,
    TypeId, UnwindCleanups,
};

use axle_hir_facts::ownership::retention::OwnershipFacts;
use axle_hir_facts::ownership::strings::OwnedStringProducers;
use axle_sema_kernel::ownership::ReleaseLedger;

use super::borrow_alias;
use super::closure_env::ClosureEnvDrop;
use super::field_plan::FieldPlan;
use super::field_store::FieldStoreRule;
use super::returns_fresh::ReturnedStorage;
use super::{ScopeSerial, Walker};
use crate::error::SemanticError;
use crate::hir_analyses::memory::launch_result::{AwaitedValues, CalleeVerdicts, ResultProofs};
use crate::hir_passes::LocalMinter;

/// The program-level tables a bare [`Walker`] borrows, owned so a test can read
/// what the walk wrote — its diagnostics, its unwind stamps — once the walker
/// is gone.
pub(super) struct Fixture {
    pub(super) errors: Vec<SemanticError>,
    pub(super) unwind_stamps: HashMap<HirNodeId, UnwindCleanups>,
    /// The fields the walker is told are single-owner.
    pub(super) field_plan: FieldPlan,
    ids: NodeIdAllocator,
    destructors: HashSet<TypeId>,
    owning_enums: HashSet<TypeId>,
    struct_values: HashSet<TypeId>,
    facts: OwnershipFacts,
    returns_owned_fresh: Vec<ReturnedStorage>,
    returns_owned_closure: Vec<Option<ClosureEnvDrop>>,
    handle_teardowns: HashMap<TypeId, FunctionId>,
    native_fns: HashSet<u32>,
    opaque_returns: HashSet<u32>,
    strings: OwnedStringProducers,
    callees: CalleeVerdicts,
}

impl Fixture {
    /// Empty tables: no destructor, no callee facts, no eligible field.
    pub(super) fn new() -> Self {
        Fixture {
            errors: Vec::new(),
            unwind_stamps: HashMap::new(),
            field_plan: FieldPlan::default(),
            ids: NodeIdAllocator::new(0),
            destructors: HashSet::new(),
            owning_enums: HashSet::new(),
            struct_values: HashSet::new(),
            facts: OwnershipFacts::from_tables(Vec::new(), Vec::new()),
            returns_owned_fresh: Vec::new(),
            returns_owned_closure: Vec::new(),
            handle_teardowns: HashMap::new(),
            native_fns: HashSet::new(),
            opaque_returns: HashSet::new(),
            strings: OwnedStringProducers::build(&HirProgram::new()),
            callees: CalleeVerdicts::new(&HirProgram::new(), HashSet::new()),
        }
    }

    /// A walker over these tables, with no scope open and no local typed.
    pub(super) fn walker(&mut self) -> Walker<'_> {
        Walker {
            ids: &mut self.ids,
            self_param: None,
            adopted_params: HashSet::new(),
            scopes: Vec::new(),
            abandoned_futures: HashSet::new(),
            next_scope_serial: ScopeSerial(0),
            local_tys: HashMap::new(),
            local_nullability: HashMap::new(),
            net_zero_pairs: HashSet::new(),
            net_zero_sources: Default::default(),
            shared_roots: HashMap::new(),
            ruled_out: HashSet::new(),
            unwind_sets: HashMap::new(),
            errors: &mut self.errors,
            fn_span: Span::new(0, 1),
            loop_scope_depth: Vec::new(),
            try_frames: Vec::new(),
            declared_throws: &[],
            types: &[],
            handed_on: HashSet::new(),
            decl_scope: HashMap::new(),
            borrow_aliases: borrow_alias::BorrowAliases::default(),
            field_aliases: HashMap::new(),
            field_plan: &self.field_plan,
            field_stores: FieldStoreRule::General {
                inlined_containers: HashSet::new(),
                initialized: HashSet::new(),
            },
            handle_teardowns: &self.handle_teardowns,
            destructors: &self.destructors,
            rebound_locals: HashSet::new(),
            named_beyond_indexing: HashSet::new(),
            dtor_elided_containers: HashSet::new(),
            owning_enums: &self.owning_enums,
            struct_values: &self.struct_values,
            sole_use_temps: Default::default(),
            minter: LocalMinter::from_seed(0),
            releases: ReleaseLedger::new(),
            facts: &self.facts,
            returns_owned_fresh: &self.returns_owned_fresh,
            returns_owned_closure: &self.returns_owned_closure,
            native_fns: &self.native_fns,
            opaque_returns: &self.opaque_returns,
            strings: &self.strings,
            unwind_stamps: &mut self.unwind_stamps,
            reclaim_locals: HashSet::new(),
            string_accumulators: Default::default(),
            reclaim_flow_sites: HashSet::new(),
            sole_object_owners: HashSet::new(),
            awaited: AwaitedValues::untraced(ResultProofs {
                ownership: &self.facts,
                strings: &self.strings,
                callees: &self.callees,
            }),
        }
    }
}

/// Hand `body` a bare walker and return the diagnostics it recorded.
pub(super) fn with_walker(body: impl FnOnce(&mut Walker<'_>)) -> Vec<SemanticError> {
    with_field_plan(FieldPlan::default(), body)
}

/// [`with_walker`], over a program whose field eligibility is `field_plan`.
pub(super) fn with_field_plan(
    field_plan: FieldPlan,
    body: impl FnOnce(&mut Walker<'_>),
) -> Vec<SemanticError> {
    let mut fx = Fixture::new();
    fx.field_plan = field_plan;
    body(&mut fx.walker());
    fx.errors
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
