//! Building the walker for one body: every fact about it that has to be read
//! before the first cleanup is inserted.
//!
//! The rewrite changes the body it walks, and a synthesised release naming a
//! buffer is not an appearance the author wrote — so each question the walk
//! asks about what the *source* does (is this binding moved out, is this handle
//! awaited, which locals are reassigned) is answered here, over the untouched
//! body, and carried as a field.
//!
//! The same construction serves the pass and its unit tests, so a test walker
//! is a walker built the way the pass builds one.
//!
//! Entry: the body with its declarations folded
//! (`walk::first_store::fold_into_declarations`) and the program-level tables.
//! Exit: a walker with an empty scope stack whose every field is frozen but the
//! ones the walk itself maintains.

use std::collections::{HashMap, HashSet};

use axle_hir_core::ids::{HirNodeId, LocalId, ParamId};
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::{CallerElements, LaunchJoins, PointerNullability};

use axle_hir::expr::UnwindCleanups;
use axle_hir::program::{HirFunction, NodeIdAllocator};

use axle_sema_decisions::recording;
use axle_sema_facts::ownership::index_only::IndexOnlyLocals;
use axle_sema_facts::ownership::reclaim::clean_move_in_locals;
use axle_sema_ownership::exits::ExitFrames;

use super::carried_fields::NamedFieldStores;
use super::walker::{BlockPosition, Unwinding, Walker};
use crate::error::SemanticError;
use crate::hir_analyses::memory::launch_result::AwaitedValues;
use crate::hir_passes::memory::drop_insertion::bindings::borrow_alias;
use crate::hir_passes::memory::drop_insertion::bindings::departing::{
    DepartingInputs, DepartingLocals, DepartureWatch,
};
use crate::hir_passes::memory::drop_insertion::bindings::departure_kinds::BodyDepartures;
use crate::hir_passes::memory::drop_insertion::bindings::drop_flags::{DropFlags, FlagInputs};
use crate::hir_passes::memory::drop_insertion::bindings::flag_candidates::Departures;
use crate::hir_passes::memory::drop_insertion::bindings::hand_release::DroppedLocals;
use crate::hir_passes::memory::drop_insertion::bindings::moved_out::MovedLocals;
use crate::hir_passes::memory::drop_insertion::bindings::net_zero_alias;
use crate::hir_passes::memory::drop_insertion::bindings::result_names::withheld_through_results;
use crate::hir_passes::memory::drop_insertion::decision::table::SiteDecisions;
use crate::hir_passes::memory::drop_insertion::elements::appearance_modes::OwnArgs;
use crate::hir_passes::memory::drop_insertion::elements::array_aliases::ArrayAliases;
use crate::hir_passes::memory::drop_insertion::elements::elem_ownership::ElementFacts;
use crate::hir_passes::memory::drop_insertion::elements::element_reclaim::LocalElementOwners;
use crate::hir_passes::memory::drop_insertion::elements::slot_shapes::AskedOf;
use crate::hir_passes::memory::drop_insertion::fields::store_rule::FieldStoreRule;
use crate::hir_passes::memory::drop_insertion::fields::taken_field::TakenFields;
use crate::hir_passes::memory::drop_insertion::fields::written_fields::WrittenFields;
use crate::hir_passes::memory::drop_insertion::handles::abandoned::abandoned_future_handles;
use crate::hir_passes::memory::drop_insertion::handles::stores::HandleStores;
use crate::hir_passes::memory::drop_insertion::ledger::release_order::shared_alias_roots;
use crate::hir_passes::memory::drop_insertion::ledger::withheld::{
    withheld_by_name, withheld_ledger,
};
use crate::hir_passes::memory::drop_insertion::program::closure_env::ClosureNames;
use crate::hir_passes::memory::drop_insertion::program::program_tables::ProgramTables;
use crate::hir_passes::memory::drop_insertion::reclaim::local_reclaim::ReclaimInputs;
use crate::hir_passes::memory::drop_insertion::reclaim::string_reclaim::{
    CalleeFacts, StringAccumulators,
};
use crate::hir_passes::memory::drop_insertion::reclaim::turns::leaving::LeavingValues;
use crate::hir_passes::LocalMinter;

/// What the walk writes into besides the body, held across a whole function
/// loop.
pub(in super::super) struct WalkSinks<'a> {
    /// Mints the nodes the walk synthesises.
    pub(in super::super) ids: &'a mut NodeIdAllocator,
    /// The diagnostics the walk reports.
    pub(in super::super) errors: &'a mut Vec<SemanticError>,
    /// The cleanups live at each raising site, stamped onto its node once the
    /// mutable borrow of the functions ends.
    pub(in super::super) unwind_stamps: &'a mut HashMap<HirNodeId, UnwindCleanups>,
}

/// Who owns the objects the arrays of one body hold.
struct ElementOwners<'a> {
    /// The awaited values the proofs follow.
    awaited: AwaitedValues<'a>,
    /// The locals whose slots hold objects nothing else can reach.
    locals: HashSet<LocalId>,
    /// The `own` parameters every caller handed such an array to.
    params: HashSet<ParamId>,
    /// The locals whose displaced element is released at the store.
    reclaimed_at_overwrite: LocalElementOwners,
}

impl<'a> ElementOwners<'a> {
    fn of(f: &HirFunction, tables: &ProgramTables<'a>) -> Self {
        let callees = tables.callee_returns();
        let awaited = AwaitedValues::of(f, tables.results);
        // Asked of this body as folded: the program's table read the one the
        // author wrote.
        let clean_temps = clean_move_in_locals(f, callees.facts);
        let element = ElementFacts {
            callees,
            slots: tables.slots(),
            awaited: &awaited,
            owned_arrays: tables.owned_arrays,
            clean_temps: &clean_temps,
            asked_of: AskedOf::TeardownArrays,
        };

        let locals = element.sole_object_owners(f);
        let handed_by_callers: Vec<ParamId> = f
            .params
            .iter()
            .filter(|p| p.caller_elements == CallerElements::SolelyOwned)
            .map(|p| p.id)
            .collect();
        let params = element
            .sole_owners_with_params(f, &handed_by_callers, OwnArgs::Keep)
            .params;

        let seeds = Self::reached_by_one_name(f, &locals);
        let reclaimed_at_overwrite = LocalElementOwners::of(f, &seeds, callees, &clean_temps);
        Self {
            awaited,
            locals,
            params,
            reclaimed_at_overwrite,
        }
    }

    /// The locals an overwrite may be judged on. Its release runs mid-scope, where
    /// a second name would be left dangling, and the rows that judge it read one
    /// name at a time.
    fn reached_by_one_name(f: &HirFunction, locals: &HashSet<LocalId>) -> HashSet<LocalId> {
        let aliases = ArrayAliases::of(f, locals);
        locals
            .iter()
            .copied()
            .filter(|local| !aliases.is_grouped(*local))
            .collect()
    }
}

impl<'a> Walker<'a> {
    /// The walker for `f` under `tables`, with no scope open.
    pub(in super::super) fn for_function(
        f: &HirFunction,
        tables: ProgramTables<'a>,
        sinks: WalkSinks<'a>,
    ) -> Self {
        let WalkSinks {
            ids,
            errors,
            unwind_stamps,
        } = sinks;
        let retention = tables.exit_retention;
        let local_tys: HashMap<LocalId, HirType> =
            f.locals.iter().map(|l| (l.id, l.ty.clone())).collect();
        let local_nullability: HashMap<LocalId, PointerNullability> =
            f.locals.iter().map(|l| (l.id, l.nullability)).collect();

        let local_names: HashMap<LocalId, String> = match recording() {
            true => f.locals.iter().map(|l| (l.id, l.name.clone())).collect(),
            false => HashMap::new(),
        };

        // Computed once: both reclaim gates read this set, so they must see one
        // answer. A local already given away (an `own` argument, a store into an
        // outliving place, a `spawn` operand) must not have its superseded value
        // reclaimed while its holder still reads it.
        let index_only = IndexOnlyLocals::of(&f.body);
        let rebound_locals = index_only.rebound().clone();
        let MovedLocals {
            all: mut moved_out,
            rebindable: rebindable_moves,
            flaggable: mut flaggable_moves,
            doors: door_counts,
        } = tables.moved_locals(f, &rebound_locals);
        let taken_along = withheld_through_results(&f.body, tables.callee_returns(), &moved_out);
        moved_out.extend(taken_along.withheld);
        flaggable_moves.extend(taken_along.joinable);
        let types = tables.reclaimable_types();
        let reclaim = ReclaimInputs {
            callees: tables.callee_returns(),
            moved_out: &moved_out,
            types,
        };
        let reclaim_locals = reclaim.eligible_reassigned_locals(f);
        let reclaim_flow_sites = reclaim.flow_extra_sites(f);
        let joined_locals =
            f.locals_stamped(|local| local.launch_joins == LaunchJoins::AwaitedAtEveryNormalExit);
        let reclaim_after_tasks = reclaim.eligible_after_tasks(f, &joined_locals);
        let dropped_by_hand = DroppedLocals::in_body(&f.body);
        let withheld_by_text =
            withheld_by_name(f, &moved_out, retention.facts, tables.raw_index_fns);
        let drop_flags = DropFlags::planned(
            f,
            FlagInputs {
                doors: tables.departure_doors(),
                door_counts: &door_counts,
                results: tables.callee_returns(),
                types,
                departures: Departures {
                    all: &moved_out,
                    flaggable: &flaggable_moves,
                },
                withheld: &withheld_by_text,
            },
        );
        let departing = DepartingLocals::of(
            f,
            DepartingInputs {
                moved_out: &moved_out,
                rebound: &rebound_locals,
                flags: &drop_flags,
                dropped: &dropped_by_hand,
                results: tables.callee_returns(),
                facts: retention.facts,
            },
        );
        let released_elsewhere = withheld_by_text.iter().map(|(local, _)| *local);
        let leaving_values = LeavingValues::of(
            f,
            moved_out.iter().copied().chain(released_elsewhere),
            retention,
        );
        let released_by_name =
            departing.without_departing_moves(drop_flags.settle_withheld(withheld_by_text));
        let elements = ElementOwners::of(f, &tables);
        let net_zero_pairs = f.locals_stamped(|l| l.refcount_pair_is_net_zero);
        let shared_roots = shared_alias_roots(f, &local_tys, &net_zero_pairs, &rebound_locals);
        let net_zero_sources = net_zero_alias::sources_of(f, &net_zero_pairs);
        let handle_stores = HandleStores::of(f);
        let mut abandoned_futures = abandoned_future_handles(f);
        abandoned_futures.extend(handle_stores.handles());
        let binder_owns_payload = f.locals_stamped(|l| l.binder_owns_payload);
        let borrow_aliases = borrow_alias::of_pattern_binders(&f.body, &binder_owns_payload);
        let sole_use_temps = tables.sole_use_temps(f);
        let departures = BodyDepartures::of(f, tables.position_facts(), &sole_use_temps);
        Walker {
            tables,
            ids,
            exits: ExitFrames::new(),
            block_position: BlockPosition::of_body(f),
            self_param: f.receiver_param(),
            adopted_params: HashSet::new(),
            caller_owned_entries: HashSet::new(),
            local_tys,
            local_nullability,
            errors,
            fn_span: f.span,
            function: f.id,
            local_names,

            // Container locals whose destructor the escape passes elided (their
            // owned graph is fully off the heap).
            dtor_elided_containers: f.locals_stamped(|l| l.frame_reclaims_owned_graph),
            binder_owns_payload,
            pending_binders: Vec::new(),
            net_zero_pairs,
            net_zero_sources,
            shared_roots,
            ruled_out: HashSet::new(),
            unwind_sets: HashMap::new(),
            decl_scope: HashMap::new(),
            awaiting_store_release: HashSet::new(),
            hand_released: HashMap::new(),
            dropped_by_hand,
            rebindable_moves,
            drop_flags,
            departures,
            decisions: SiteDecisions::default(),
            decisions_of_copies: SiteDecisions::default(),
            unwinding: Unwinding::NotStarted,
            departing,
            departure_watch: DepartureWatch::default(),
            handed_on: HashSet::new(),
            store_epilogue: Vec::new(),
            foreign_choice: None,
            borrow_aliases,
            field_aliases: HashMap::new(),
            field_stores: FieldStoreRule::for_function(f),
            written_fields: WrittenFields::of(f),
            abandoned_futures,
            machine: f.machine,
            handle_stores,
            index_only,
            rebound_locals,
            sole_use_temps,

            // Seeded past every existing id so a hoisted return temp (the
            // `Return` arm of `walk::stmt`) cannot collide with a binding the
            // body already uses.
            minter: LocalMinter::for_function(f),
            releases: withheld_ledger(f, &released_by_name),
            unwind_stamps,
            reclaim_locals,
            reclaim_after_tasks,
            joined_locals,
            string_accumulators: StringAccumulators::of(
                f,
                CalleeFacts {
                    ownership: retention.facts,
                    strings: retention.strings,
                    native_fns: tables.native_fns,
                },
            ),
            reclaim_flow_sites,
            sole_object_owners: elements.locals,
            sole_closure_names: ClosureNames::of(f, tables.closure_returns()).kept_to_themselves(),
            sole_object_params: elements.params,
            element_reclaim_locals: elements.reclaimed_at_overwrite,
            awaited: elements.awaited,
            moved_out,
            named_field_stores: NamedFieldStores::of(&f.body),
            taken_fields: TakenFields::of(f, tables.types),
            leaving_values,
            mixed_by_turns: HashSet::new(),
        }
    }
}
