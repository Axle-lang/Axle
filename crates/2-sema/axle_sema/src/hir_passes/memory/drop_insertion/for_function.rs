//! Building the walker for one body: every fact about it that has to be read
//! before the first cleanup is inserted.
//!
//! The rewrite changes the body it walks, and a synthesised release naming a
//! buffer is not an appearance the author wrote — so each question the walk asks
//! about what the *source* does (is this binding moved out, is this handle
//! awaited, which locals are reassigned) is answered here, over the untouched
//! body, and carried as a field. The same construction serves the pass and its
//! unit tests, so a test walker is a walker built the way the pass builds one.
//!
//! Entry: the body with its declarations folded
//! ([`super::first_store::fold_into_declarations`]) and the program-level tables.
//! Exit: a walker with an empty scope stack whose every field is frozen but the
//! ones the walk itself maintains.

use std::collections::{HashMap, HashSet};

use axle_hir::{
    collect_binding_writes, HirFunction, HirNodeId, HirType, LocalId, NodeIdAllocator,
    PointerNullability, UnwindCleanups,
};

use super::borrow_alias::BorrowAliases;
use super::collectors::collect_named_beyond_indexing;
use super::field_store::FieldStoreRule;
use super::future_handle::abandoned_future_handles;
use super::handle_store::HandleStores;
use super::moved_out::{collect_moved_out, TeardownFacts};
use super::net_zero_alias::NetZeroSources;
use super::program_tables::ProgramTables;
use super::release_order::shared_alias_roots;
use super::scope::ScopeSerial;
use super::string_reclaim::{CalleeFacts, StringAccumulators};
use super::walker::{BlockPosition, Walker};
use super::withheld::{withheld_by_name, withheld_ledger};
use super::{elem_ownership, local_reclaim, sole_use_temps};
use crate::error::SemanticError;
use crate::hir_analyses::memory::launch_result::AwaitedValues;
use crate::hir_passes::LocalMinter;

impl<'a> Walker<'a> {
    /// The walker for `f` under `tables`, with no scope open.
    pub(super) fn for_function(
        f: &HirFunction,
        tables: ProgramTables<'a>,
        ids: &'a mut NodeIdAllocator,
        errors: &'a mut Vec<SemanticError>,
        unwind_stamps: &'a mut HashMap<HirNodeId, UnwindCleanups>,
    ) -> Self {
        let retention = tables.exit_retention;
        let local_tys: HashMap<LocalId, HirType> =
            f.locals.iter().map(|l| (l.id, l.ty.clone())).collect();
        let local_nullability: HashMap<LocalId, PointerNullability> =
            f.locals.iter().map(|l| (l.id, l.nullability)).collect();
        // Computed once: both reclaim gates read this set, so they must see one
        // answer. A local already given away (an `own` argument, a store into an
        // outliving place, a `spawn` operand) must not have its superseded value
        // reclaimed while its holder still reads it.
        let (rebound_locals, _) = collect_binding_writes(&f.body);
        let moved_out = collect_moved_out(
            &f.body,
            retention.facts,
            tables.results,
            TeardownFacts {
                destructors: tables.destructors,
                rebound_locals: &rebound_locals,
                handle_classes: tables.handle_teardowns,
            },
        );
        let value_destructors = tables.value_destructors();
        let reclaim_locals = local_reclaim::eligible_reassigned_locals(
            f,
            retention.facts,
            tables.returns_owned_fresh,
            &moved_out,
            &value_destructors,
        );
        let reclaim_flow_sites = local_reclaim::flow_extra_sites(
            f,
            retention.facts,
            tables.returns_owned_fresh,
            &moved_out,
            &value_destructors,
        );
        let released_by_name =
            withheld_by_name(f, &moved_out, retention.facts, tables.raw_index_fns);
        let awaited = AwaitedValues::of(f, tables.results);
        let sole_object_owners = elem_ownership::sole_object_owners(
            f,
            retention.facts,
            tables.returns_owned_fresh,
            tables.destructors,
            &awaited,
        );
        let net_zero_pairs = f.locals_stamped(|l| l.refcount_pair_is_net_zero);
        let shared_roots = shared_alias_roots(f, &local_tys, &net_zero_pairs, &rebound_locals);
        let net_zero_sources = NetZeroSources::of_function(f, &net_zero_pairs);
        let handle_stores = HandleStores::of(f);
        let mut abandoned_futures = abandoned_future_handles(f);
        abandoned_futures.extend(handle_stores.handles());
        Walker {
            ids,
            scopes: Vec::new(),
            next_scope_serial: ScopeSerial(0),
            block_position: BlockPosition::of_body(f),
            self_param: f.receiver_param(),
            adopted_params: HashSet::new(),
            local_tys,
            local_nullability,
            errors,
            fn_span: f.span,
            // Container locals whose destructor the escape passes elided (their
            // owned graph is fully off the heap).
            dtor_elided_containers: f.locals_stamped(|l| l.frame_reclaims_owned_graph),
            net_zero_pairs,
            net_zero_sources,
            shared_roots,
            ruled_out: HashSet::new(),
            unwind_sets: HashMap::new(),
            loop_scope_depth: Vec::new(),
            try_frames: Vec::new(),
            declared_throws: tables.declared_throws,
            types: tables.types,
            decl_scope: HashMap::new(),
            handed_on: HashSet::new(),
            borrow_aliases: BorrowAliases::default(),
            field_aliases: HashMap::new(),
            field_plan: tables.field_plan,
            field_stores: FieldStoreRule::for_function(f),
            handle_teardowns: tables.handle_teardowns,
            abandoned_futures,
            in_async_body: f.is_async,
            handle_stores,
            destructors: tables.destructors,
            named_beyond_indexing: collect_named_beyond_indexing(&f.body),
            rebound_locals,
            owning_enums: tables.owning_enums,
            struct_values: tables.struct_values,
            sole_use_temps: sole_use_temps::SoleUseTemps::of(f, retention.facts, retention.strings),
            // Seeded past every existing id so a hoisted return temp (the
            // `Return` arm of `handle_stmt`) cannot collide with a binding the
            // body already uses.
            minter: LocalMinter::for_function(f),
            releases: withheld_ledger(f, &released_by_name),
            returns_owned_fresh: tables.returns_owned_fresh,
            returns_owned_closure: tables.returns_owned_closure,
            exit_retention: retention,
            native_fns: tables.native_fns,
            opaque_returns: tables.opaque_returns,
            unwind_stamps,
            reclaim_locals,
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
            awaited,
            moved_out,
            value_destructors,
        }
    }
}
