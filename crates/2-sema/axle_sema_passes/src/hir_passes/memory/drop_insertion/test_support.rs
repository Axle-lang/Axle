//! Scratch fixtures the pass's unit tests are built from.
//!
//! A [`Walker`] borrows half a dozen tables, so a test cannot own one: the
//! tables have to outlive it. [`Fixture`] owns them, and every test module in
//! the pass builds its walker from one through [`Walker::for_function`] — the
//! construction the pass itself uses. A second copy of it would be a second
//! model of the pass's state, and it drifts the way any duplicated fact does.
//!
//! A test over a real front-end program reads the tables the pass computes for
//! it, through [`with_program_tables`], rather than assembling them by hand.

use std::collections::{HashMap, HashSet};

use axle_diagnostics::Span;
use axle_hir_core::ids::{FunctionId, HirNodeId, LocalId, TypeId};
use axle_hir_core::naming;
use axle_hir_core::ty::HirType;

use axle_hir::expr::{HirExpr, HirExprKind, UnwindCleanups};
use axle_hir::program::{HirFunction, HirProgram, HirTypeDef, NodeIdAllocator};
use axle_hir::stmt::HirBlock;

use axle_sema_facts::ownership::retention::OwnershipFacts;

use super::elements::element_reclaim::FieldElementOwners;
use super::elements::fresh_arrays::FreshArrayProducers;
use super::elements::lent_array_params::LentArrayParams;
use super::elements::owned_array_producers::OwnedArrayProducers;
use super::fields::field_plan::FieldPlan;
use super::program::callee_returns::TraitDispatch;
use super::program::closure_env::ClosureEnvDrop;
use super::program::program_facts::ProgramFacts;
use super::program::program_tables::ProgramTables;
use super::program::returns_fresh::ReturnedStorage;
use super::unwind::unwind_reach::Raised;
use super::walk::exit_retention::ExitRetention;
use super::walk::for_function::WalkSinks;
use super::walk::walker::Walker;
use crate::error::SemanticError;
use crate::hir_analyses::memory::launch_result::ResultFacts;

/// The program-level tables a bare [`Walker`] borrows, owned so a test can read
/// what the walk wrote — its diagnostics, its unwind stamps — once the walker
/// is gone.
pub(super) struct Fixture {
    pub(super) errors: Vec<SemanticError>,
    pub(super) unwind_stamps: HashMap<HirNodeId, UnwindCleanups>,
    /// The fields the walker is told are single-owner.
    pub(super) field_plan: FieldPlan,
    /// The fields the walker is told own their element slots.
    element_fields: FieldElementOwners,
    ids: NodeIdAllocator,
    destructors: HashSet<TypeId>,
    owning_enums: HashSet<TypeId>,
    struct_values: HashSet<TypeId>,
    value_destructors: HashSet<TypeId>,
    trait_ids: HashSet<TypeId>,
    handle_classes: HashSet<TypeId>,
    facts: OwnershipFacts,
    returns_owned_fresh: Vec<ReturnedStorage>,
    trait_dispatch: TraitDispatch,
    returns_owned_closure: Vec<Option<ClosureEnvDrop>>,
    handle_teardowns: HashMap<TypeId, FunctionId>,
    native_fns: HashSet<FunctionId>,
    unminted_returns: HashSet<FunctionId>,
    raw_index_fns: HashSet<FunctionId>,
    /// What each function declares it throws, indexed by function id.
    pub(super) declared_throws: Vec<Raised>,
    types: Vec<(TypeId, HirTypeDef)>,
    results: ResultFacts,
    fresh_arrays: FreshArrayProducers,
    owned_arrays: OwnedArrayProducers,
    lent_arrays: LentArrayParams,
}

/// A `finally` that runs nothing.
pub(super) fn empty_finally() -> HirBlock {
    HirBlock::new(Vec::new(), Span::new(0, 1))
}

impl Fixture {
    /// Empty tables: no destructor, no callee facts, no eligible field.
    pub(super) fn new() -> Self {
        Fixture {
            errors: Vec::new(),
            unwind_stamps: HashMap::new(),
            field_plan: FieldPlan::default(),
            element_fields: FieldElementOwners::default(),
            ids: NodeIdAllocator::new(0),
            destructors: HashSet::new(),
            owning_enums: HashSet::new(),
            struct_values: HashSet::new(),
            value_destructors: HashSet::new(),
            trait_ids: HashSet::new(),
            handle_classes: HashSet::new(),
            facts: OwnershipFacts::from_tables(Vec::new(), Vec::new()),
            returns_owned_fresh: Vec::new(),
            trait_dispatch: TraitDispatch::default(),
            returns_owned_closure: Vec::new(),
            handle_teardowns: HashMap::new(),
            native_fns: HashSet::new(),
            unminted_returns: HashSet::new(),
            raw_index_fns: HashSet::new(),
            declared_throws: Vec::new(),
            types: Vec::new(),
            results: ResultFacts::from_stamps(&HirProgram::new()),
            fresh_arrays: FreshArrayProducers::default(),
            owned_arrays: OwnedArrayProducers::default(),
            lent_arrays: LentArrayParams::default(),
        }
    }

    /// A walker over these tables for a function with no body, no scope open and
    /// no local typed.
    pub(super) fn walker(&mut self) -> Walker<'_> {
        let empty = HirFunction {
            span: Span::new(0, 1),
            ..Default::default()
        };
        self.walker_for(&empty)
    }

    /// A walker over these tables for `f`, with no scope open.
    pub(super) fn walker_for(&mut self, f: &HirFunction) -> Walker<'_> {
        let tables = ProgramTables {
            field_plan: &self.field_plan,
            element_fields: &self.element_fields,
            destructors: &self.destructors,
            owning_enums: &self.owning_enums,
            struct_values: &self.struct_values,
            value_destructors: &self.value_destructors,
            trait_ids: &self.trait_ids,
            handle_classes: &self.handle_classes,
            exit_retention: ExitRetention {
                facts: &self.facts,
                strings: &self.results.strings,
                fresh_arrays: &self.fresh_arrays,
                owned_arrays: &self.owned_arrays,
            },
            owned_arrays: &self.owned_arrays,
            lent_arrays: &self.lent_arrays,
            returns_owned_fresh: &self.returns_owned_fresh,
            trait_dispatch: &self.trait_dispatch,
            returns_owned_closure: &self.returns_owned_closure,
            native_fns: &self.native_fns,
            raw_index_fns: &self.raw_index_fns,
            declared_throws: &self.declared_throws,
            types: &self.types,
            unminted_returns: &self.unminted_returns,
            handle_teardowns: &self.handle_teardowns,
            results: self.results.proofs(&self.facts),
        };
        Walker::for_function(
            f,
            tables,
            WalkSinks {
                ids: &mut self.ids,
                errors: &mut self.errors,
                unwind_stamps: &mut self.unwind_stamps,
            },
        )
    }
}

/// Lend `body` the [`ProgramTables`] the pass computes for `program`, built by
/// [`ProgramFacts::of`] as the driver builds them.
pub(super) fn with_program_tables<R>(
    program: &HirProgram,
    body: impl FnOnce(ProgramTables<'_>) -> R,
) -> R {
    let facts = ProgramFacts::of(program);
    body(facts.tables(&program.types, &program.stdlib_handle_teardowns))
}

/// The locals of `f` the pass gave a drop flag, by the names the author wrote,
/// in the function's own order.
///
/// The flag planner reads a body as it enters the pass, and a test only holds
/// the body the pass left: a mark wraps the operand of the door it guards, and
/// a deferred body is copied onto the exits. The flag the pass declared is what
/// the plan decided, read off the output.
pub(super) fn flagged_names(f: &HirFunction) -> Vec<String> {
    let declared: HashSet<&str> = f.locals.iter().map(|local| local.name.as_str()).collect();
    f.locals
        .iter()
        .filter(|local| declared.contains(naming::moved_flag_temp(local.id).as_str()))
        .map(|local| local.name.clone())
        .collect()
}

/// The local of `f` the author wrote as `name`.
pub(super) fn local_named(f: &HirFunction, name: &str) -> LocalId {
    f.locals
        .iter()
        .find(|local| local.name == name)
        .map(|local| local.id)
        .expect("the body declares a local of this name")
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

/// A dynamic `i8[]`: what a call hands back when it names storage, and the type
/// of every local operand the tests build.
pub(super) fn owned_buffer() -> HirType {
    HirType::HeapOwned(Box::new(HirType::I8))
}

/// A `Local` operand, the shape a `drop a` carries.
pub(super) fn local_operand(local: LocalId) -> HirExpr {
    HirExpr::new(
        HirNodeId::new(u32::from(local)),
        Span::new(0, 1),
        owned_buffer(),
        HirExprKind::Local(local),
    )
}
