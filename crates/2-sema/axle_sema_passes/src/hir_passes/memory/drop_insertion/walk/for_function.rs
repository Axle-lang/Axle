//! Building the walker for one body: every fact about it that has to be read
//! before the first cleanup is inserted.
//!
//! The rewrite changes the body it walks, and a synthesised release naming a
//! buffer is not an appearance the author wrote — so each question the walk
//! asks about what the *source* does (is this binding moved out, is this handle
//! awaited, which locals are reassigned) is answered first, over the untouched
//! body (`walk::body_facts`), and carried as a field.
//!
//! The same construction serves the pass and its unit tests, so a test walker
//! is a walker built the way the pass builds one.
//!
//! Entry: the body with its declarations folded
//! (`stores::first_store::fold_into_declarations`) and the program-level tables.
//! Exit: a walker with an empty scope stack whose every field is frozen but the
//! ones the walk itself maintains.

use std::collections::{HashMap, HashSet};

use axle_hir_core::ids::{HirNodeId, LocalId};
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::PointerNullability;

use axle_hir::expr::UnwindCleanups;
use axle_hir::program::{HirFunction, NodeIdAllocator};

use axle_sema_decisions::recording;
use axle_sema_ownership::exits::ExitFrames;
use axle_sema_ownership::CountTable;

use super::body_facts::{ElementOwners, ExitReleases, LeavingNames, SharedNames, StoreReleases};
use super::carried_fields::NamedFieldStores;
use super::walker::{Unwinding, Walker};
use crate::error::SemanticError;
use crate::hir_passes::memory::drop_insertion::bindings::departing::DepartureWatch;
use crate::hir_passes::memory::drop_insertion::bindings::departure_kinds::BodyDepartures;
use crate::hir_passes::memory::drop_insertion::decision::table::SiteDecisions;
use crate::hir_passes::memory::drop_insertion::elements::kept_arrays::arrays_owning_while_kept;
use crate::hir_passes::memory::drop_insertion::fields::store_rule::FieldStoreRule;
use crate::hir_passes::memory::drop_insertion::fields::taken_field::TakenFields;
use crate::hir_passes::memory::drop_insertion::fields::written_fields::WrittenFields;
use crate::hir_passes::memory::drop_insertion::handles::abandoned::abandoned_future_handles;
use crate::hir_passes::memory::drop_insertion::handles::stores::HandleStores;
use crate::hir_passes::memory::drop_insertion::position::BlockPosition;
use crate::hir_passes::memory::drop_insertion::program::closure_env::ClosureNames;
use crate::hir_passes::memory::drop_insertion::program::program_tables::ProgramTables;
use crate::hir_passes::memory::drop_insertion::reclaim::string_reclaim::{
    CalleeFacts, StringAccumulators,
};
use crate::hir_passes::memory::drop_insertion::unwind::still_owned::StillOwned;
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

        let local_names: HashMap<LocalId, String> = match recording() {
            true => f.locals.iter().map(|l| (l.id, l.name.clone())).collect(),
            false => HashMap::new(),
        };

        let elements = ElementOwners::of(f, &tables);
        let leaving = LeavingNames::of(f, &tables, &elements);
        let stores = StoreReleases::of(f, &tables, &leaving.moved.all);
        let exits = ExitReleases::of(f, &tables, &leaving, &stores.null_starts);
        let owning_while_kept =
            arrays_owning_while_kept(f, &tables, &exits.drop_flags, &elements.locals);
        let shared = SharedNames::of(f, &tables, &local_tys, leaving.index_only.rebound());

        let handle_stores = HandleStores::of(f);
        let mut abandoned_futures = abandoned_future_handles(f);
        abandoned_futures.extend(handle_stores.given_up_at_exit());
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
            binder_owns_payload: shared.owning_binders,
            pending_binders: Vec::new(),
            net_zero_pairs: shared.net_zero_pairs,
            net_zero_sources: shared.net_zero_sources,
            shared_roots: shared.shared_roots,
            ruled_out: HashSet::new(),
            unwind_sets: HashMap::new(),
            decl_scope: HashMap::new(),
            null_starts: stores.null_starts,
            hand_released: HashMap::new(),
            dropped_by_hand: exits.dropped_by_hand,
            rebindable_moves: leaving.moved.rebindable,
            drop_flags: exits.drop_flags,
            departures,
            decisions: SiteDecisions::default(),
            decisions_of_copies: SiteDecisions::default(),
            counts: CountTable::default(),
            unwinding: Unwinding::NotStarted,
            departing: exits.departing,
            departure_watch: DepartureWatch::default(),
            handed_on: HashSet::new(),
            store_epilogue: Vec::new(),
            foreign_choice: None,
            borrow_aliases: shared.borrow_aliases,
            field_aliases: HashMap::new(),
            field_stores: FieldStoreRule::for_function(f),
            written_fields: WrittenFields::of(f),
            abandoned_futures,
            machine: f.machine,
            handle_stores,
            rebound_locals: leaving.index_only.rebound().clone(),
            index_only: leaving.index_only,
            sole_use_temps,

            // Seeded past every existing id so a hoisted return temp (the
            // `Return` arm of `walk::stmt`) cannot collide with a binding the
            // body already uses.
            minter: LocalMinter::for_function(f),
            releases: exits.ledger,
            unwind_stamps,
            still_owned: StillOwned::default(),
            reclaim_locals: stores.at_every_store,
            reclaim_after_tasks: stores.after_the_tasks,
            lent_to_tasks: stores.lent_to_tasks,
            string_accumulators: StringAccumulators::of(
                f,
                CalleeFacts {
                    ownership: retention.facts,
                    strings: retention.strings,
                    native_fns: tables.native_fns,
                },
            ),
            reclaim_flow_sites: stores.at_these_stores,
            sole_object_owners: elements.locals,
            owning_while_kept,
            placed_in_slots: leaving.placed_in_slots,
            slots_left: HashSet::new(),
            sole_closure_names: ClosureNames::of(f, tables.closure_returns()).kept_to_themselves(),
            sole_object_params: elements.params,
            read_past_stores: stores.held_parts.read_past,
            given_out_of: stores.held_parts.given_out_of,
            element_reclaim_locals: elements.reclaimed_at_overwrite,
            awaited: elements.awaited,
            moved_out: leaving.moved.all,
            named_field_stores: NamedFieldStores::of(&f.body),
            taken_fields: TakenFields::of(f, tables.types),
            leaving_values: exits.leaving_values,
            mixed_by_turns: HashSet::new(),
        }
    }
}
