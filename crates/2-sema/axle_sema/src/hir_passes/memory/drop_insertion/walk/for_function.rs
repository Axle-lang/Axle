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

use axle_hir::{
    collect_binding_writes, CallerElements, HirFunction, HirNodeId, HirType, LocalId,
    NodeIdAllocator, ParamId, PointerNullability, UnwindCleanups,
};
use axle_hir_facts::ownership::index_only::IndexOnlyLocals;
use axle_hir_facts::ownership::reclaim::clean_move_in_locals;

use axle_sema_kernel::ownership::ExitFrames;

use super::walker::{BlockPosition, Walker};
use crate::error::SemanticError;
use crate::hir_analyses::memory::launch_result::AwaitedValues;
use crate::hir_passes::memory::drop_insertion::bindings::borrow_alias;
use crate::hir_passes::memory::drop_insertion::bindings::call_moves::CallMoves;
use crate::hir_passes::memory::drop_insertion::bindings::departing::{
    DepartingInputs, DepartingLocals, DepartureWatch,
};
use crate::hir_passes::memory::drop_insertion::bindings::drop_flags::{DropFlags, FlagInputs};
use crate::hir_passes::memory::drop_insertion::bindings::flag_candidates::Departures;
use crate::hir_passes::memory::drop_insertion::bindings::hand_release::DroppedLocals;
use crate::hir_passes::memory::drop_insertion::bindings::moved_out::{
    collect_moved_out, MovedLocals, TeardownFacts,
};
use crate::hir_passes::memory::drop_insertion::bindings::net_zero_alias;
use crate::hir_passes::memory::drop_insertion::bindings::reclaimable_ty::ReclaimableTypes;
use crate::hir_passes::memory::drop_insertion::bindings::result_names::withheld_through_results;
use crate::hir_passes::memory::drop_insertion::bindings::sole_use_temps;
use crate::hir_passes::memory::drop_insertion::decision::table::SiteDecisions;
use crate::hir_passes::memory::drop_insertion::elements::appearance_modes::OwnArgs;
use crate::hir_passes::memory::drop_insertion::elements::array_aliases::ArrayAliases;
use crate::hir_passes::memory::drop_insertion::elements::elem_ownership::{AskedOf, ElementFacts};
use crate::hir_passes::memory::drop_insertion::elements::element_reclaim::LocalElementOwners;
use crate::hir_passes::memory::drop_insertion::fields::store_rule::FieldStoreRule;
use crate::hir_passes::memory::drop_insertion::fields::written_fields::WrittenFields;
use crate::hir_passes::memory::drop_insertion::handles::abandoned::abandoned_future_handles;
use crate::hir_passes::memory::drop_insertion::handles::stores::HandleStores;
use crate::hir_passes::memory::drop_insertion::ledger::release_order::shared_alias_roots;
use crate::hir_passes::memory::drop_insertion::ledger::withheld::{
    withheld_by_name, withheld_ledger,
};
use crate::hir_passes::memory::drop_insertion::program::callee_returns::CalleeReturns;
use crate::hir_passes::memory::drop_insertion::program::program_tables::ProgramTables;
use crate::hir_passes::memory::drop_insertion::reclaim::local_reclaim::ReclaimInputs;
use crate::hir_passes::memory::drop_insertion::reclaim::string_reclaim::{
    CalleeFacts, StringAccumulators,
};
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

        // Computed once: both reclaim gates read this set, so they must see one
        // answer. A local already given away (an `own` argument, a store into an
        // outliving place, a `spawn` operand) must not have its superseded value
        // reclaimed while its holder still reads it.
        let rebound_locals = collect_binding_writes(&f.body).locals;
        let call_moves = CallMoves {
            facts: retention.facts,
            results: tables.results,
            handle_classes: tables.handle_teardowns,
        };
        let MovedLocals {
            all: mut moved_out,
            rebindable: rebindable_moves,
            flaggable: flaggable_moves,
            kinds: departure_kinds,
        } = collect_moved_out(
            &f.body,
            call_moves,
            TeardownFacts {
                destructors: tables.destructors,
                rebound_locals: &rebound_locals,
            },
        );
        let callee_results = CalleeReturns {
            facts: retention.facts,
            proven: tables.returns_owned_fresh,
            dispatch: tables.trait_dispatch,
        };
        let taken_along = withheld_through_results(&f.body, callee_results, &moved_out);
        moved_out.extend(taken_along);
        let reclaim = ReclaimInputs {
            facts: retention.facts,
            returns_owned_fresh: tables.returns_owned_fresh,
            moved_out: &moved_out,
            types: ReclaimableTypes {
                value_destructors: tables.value_destructors,
                traits: tables.trait_ids,
                owning_enums: tables.owning_enums,
            },
        };
        let reclaim_locals = reclaim.eligible_reassigned_locals(f);
        let reclaim_flow_sites = reclaim.flow_extra_sites(f);
        let reclaim_after_tasks = reclaim.eligible_after_tasks(f);
        let dropped_by_hand = DroppedLocals::in_body(&f.body);
        let withheld_by_text =
            withheld_by_name(f, &moved_out, retention.facts, tables.raw_index_fns);
        let drop_flags = DropFlags::planned(
            f,
            FlagInputs {
                calls: call_moves,
                results: CalleeReturns {
                    facts: retention.facts,
                    proven: tables.returns_owned_fresh,
                    dispatch: tables.trait_dispatch,
                },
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
                results: CalleeReturns {
                    facts: retention.facts,
                    proven: tables.returns_owned_fresh,
                    dispatch: tables.trait_dispatch,
                },
                facts: retention.facts,
            },
        );
        let released_by_name =
            departing.without_departing_moves(drop_flags.without_flagged_moves(withheld_by_text));
        let awaited = AwaitedValues::of(f, tables.results);
        let clean_temps = clean_move_in_locals(f, retention.facts);
        let element_facts = ElementFacts {
            facts: retention.facts,
            returns_fresh: tables.returns_owned_fresh,
            trait_dispatch: tables.trait_dispatch,
            has_dtor: tables.destructors,
            traits: tables.trait_ids,
            awaited: &awaited,
            owned_arrays: tables.owned_arrays.verdicts(),
            types: tables.types,
            handle_classes: tables.handle_classes,
            clean_temps: &clean_temps,
            asked_of: AskedOf::TeardownArrays,
        };
        let sole_object_owners = element_facts.sole_object_owners(f);
        let handed_sole_elements: Vec<ParamId> = f
            .params
            .iter()
            .filter(|p| p.caller_elements == CallerElements::SolelyOwned)
            .map(|p| p.id)
            .collect();
        let sole_object_params = element_facts
            .sole_owners_with_params(f, &handed_sole_elements, OwnArgs::Keep)
            .params;

        // The stricter question an element overwrite asks: a release that runs
        // mid-scope may not leave a second name dangling. Seeded by the teardown
        // proof, refined by the reclaim rows; a buffer two names reach is not
        // seeded, since the rows judge one name at a time.
        let array_aliases = ArrayAliases::of(f, &sole_object_owners);
        let reclaim_seeds: HashSet<LocalId> = sole_object_owners
            .iter()
            .copied()
            .filter(|local| !array_aliases.is_grouped(*local))
            .collect();
        let element_reclaim_locals = LocalElementOwners::of(
            f,
            &reclaim_seeds,
            retention.facts,
            tables.returns_owned_fresh,
            tables.trait_dispatch,
        );
        let net_zero_pairs = f.locals_stamped(|l| l.refcount_pair_is_net_zero);
        let shared_roots = shared_alias_roots(f, &local_tys, &net_zero_pairs, &rebound_locals);
        let net_zero_sources = net_zero_alias::sources_of(f, &net_zero_pairs);
        let handle_stores = HandleStores::of(f);
        let mut abandoned_futures = abandoned_future_handles(f);
        abandoned_futures.extend(handle_stores.handles());
        let binder_owns_payload = f.locals_stamped(|l| l.binder_owns_payload);
        let borrow_aliases = borrow_alias::of_pattern_binders(&f.body, &binder_owns_payload);
        Walker {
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
            declared_throws: tables.declared_throws,
            types: tables.types,
            trait_ids: tables.trait_ids,
            handle_classes: tables.handle_classes,
            decl_scope: HashMap::new(),
            awaiting_store_release: HashSet::new(),
            hand_released: HashMap::new(),
            dropped_by_hand,
            call_moves,
            rebindable_moves,
            drop_flags,
            departure_kinds,
            decisions: SiteDecisions::default(),
            departing,
            departure_watch: DepartureWatch::default(),
            handed_on: HashSet::new(),
            store_epilogue: Vec::new(),
            borrow_aliases,
            field_aliases: HashMap::new(),
            field_plan: tables.field_plan,
            field_stores: FieldStoreRule::for_function(f),
            written_fields: WrittenFields::of(f),
            handle_teardowns: tables.handle_teardowns,
            abandoned_futures,
            in_async_body: f.is_async,
            handle_stores,
            destructors: tables.destructors,
            index_only: IndexOnlyLocals::of(&f.body),
            rebound_locals,
            owning_enums: tables.owning_enums,
            struct_values: tables.struct_values,
            sole_use_temps: sole_use_temps::SoleUseTemps::of(f, retention.facts, retention.strings),

            // Seeded past every existing id so a hoisted return temp (the
            // `Return` arm of `walk::stmt`) cannot collide with a binding the
            // body already uses.
            minter: LocalMinter::for_function(f),
            releases: withheld_ledger(f, &released_by_name),
            returns_owned_fresh: tables.returns_owned_fresh,
            trait_dispatch: tables.trait_dispatch,
            returns_owned_closure: tables.returns_owned_closure,
            exit_retention: retention,
            native_fns: tables.native_fns,
            opaque_returns: tables.opaque_returns,
            unwind_stamps,
            reclaim_locals,
            reclaim_after_tasks,
            string_accumulators: StringAccumulators::of(
                f,
                CalleeFacts {
                    ownership: retention.facts,
                    strings: retention.strings,
                    native_fns: tables.native_fns,
                },
            ),
            reclaim_flow_sites,
            sole_object_owners,
            sole_object_params,
            element_reclaim_locals,
            element_fields: tables.element_fields,
            awaited,
            moved_out,
            value_destructors: tables.value_destructors,
        }
    }
}
