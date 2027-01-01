//! What a body says of its locals, read before the walk inserts a cleanup.
//!
//! Five questions, each asked of the untouched body and answered once. An arrow
//! leads to a question that reads the answer above it.
//!
//! ```text
//!  ElementOwners    who owns the objects the arrays hold
//!       │
//!       ▼
//!  LeavingNames     which names leave the body, and by which door
//!       │
//!       ├──► StoreReleases     what a store displaces and must release
//!       │         │
//!       ▼         ▼
//!  ExitReleases     which names an exit releases, and when it does not
//!
//!  SharedNames      which names stand for a value another one holds
//! ```
//!
//! Entry: the body as folded by `stores::first_store`. Exit: `walk::for_function`
//! moves each answer into the walker; nothing here is written again.

use std::collections::{HashMap, HashSet};

use axle_hir_core::ids::{HirNodeId, LocalId, ParamId};
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::{CallerElements, LaunchJoins};

use axle_hir::expr::HirExpr;
use axle_hir::program::HirFunction;

use axle_sema_facts::ownership::clean_move_ins::clean_move_in_locals;
use axle_sema_facts::ownership::index_only::IndexOnlyLocals;
use axle_sema_ownership::ledger::ReleaseLedger;
use axle_sema_ownership::reach::Reach;

use crate::hir_analyses::memory::launch_result::AwaitedValues;
use crate::hir_passes::memory::drop_insertion::bindings::borrow_alias;
use crate::hir_passes::memory::drop_insertion::bindings::departing::{
    DepartingInputs, DepartingLocals,
};
use crate::hir_passes::memory::drop_insertion::bindings::drop_flags::{DropFlags, FlagInputs};
use crate::hir_passes::memory::drop_insertion::bindings::flag_candidates::Departures;
use crate::hir_passes::memory::drop_insertion::bindings::hand_release::DroppedLocals;
use crate::hir_passes::memory::drop_insertion::bindings::moved_out::MovedLocals;
use crate::hir_passes::memory::drop_insertion::bindings::net_zero_alias;
use crate::hir_passes::memory::drop_insertion::bindings::null_start::NullStarts;
use crate::hir_passes::memory::drop_insertion::bindings::read_past_store::{held_parts, HeldParts};
use crate::hir_passes::memory::drop_insertion::bindings::result_names::withheld_through_results;
use crate::hir_passes::memory::drop_insertion::elements::appearance_modes::OwnArgs;
use crate::hir_passes::memory::drop_insertion::elements::array_aliases::ArrayAliases;
use crate::hir_passes::memory::drop_insertion::elements::body_values::BodyValues;
use crate::hir_passes::memory::drop_insertion::elements::elem_ownership::ElementFacts;
use crate::hir_passes::memory::drop_insertion::elements::element_reclaim::LocalElementOwners;
use crate::hir_passes::memory::drop_insertion::elements::placed_names::names_placed_in_slots;
use crate::hir_passes::memory::drop_insertion::elements::slot_shapes::AskedOf;
use crate::hir_passes::memory::drop_insertion::ledger::release::{Backed, ReleasePlan, Withheld};
use crate::hir_passes::memory::drop_insertion::ledger::release_order::shared_alias_roots;
use crate::hir_passes::memory::drop_insertion::ledger::withheld::{
    withheld_by_name, withheld_ledger,
};
use crate::hir_passes::memory::drop_insertion::program::program_tables::ProgramTables;
use crate::hir_passes::memory::drop_insertion::reclaim::local_reclaim::ReclaimInputs;
use crate::hir_passes::memory::drop_insertion::reclaim::turns::leaving::LeavingValues;

/// Who owns the objects the arrays of one body hold.
pub(super) struct ElementOwners<'a> {
    /// Which awaited values this frame owns.
    pub(super) awaited: AwaitedValues<'a>,
    /// The locals whose slots hold objects nothing else can reach.
    pub(super) locals: HashSet<LocalId>,
    /// The `own` parameters every caller handed such an array to.
    pub(super) params: HashSet<ParamId>,
    /// The locals whose displaced element is released at the store.
    pub(super) reclaimed_at_overwrite: LocalElementOwners,
}

impl<'a> ElementOwners<'a> {
    pub(super) fn of(f: &HirFunction, tables: &ProgramTables<'a>) -> Self {
        let callees = tables.callee_returns();
        let values = BodyValues::of(f, tables.results);
        // Asked of this body as folded: the program's table read the one the
        // author wrote.
        let clean_temps = clean_move_in_locals(f, callees.facts, &callees);
        let element = ElementFacts {
            callees,
            slots: tables.slots(),
            values: &values,
            owned_arrays: tables.owned_arrays,
            lent_arrays: tables.lent_arrays,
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
        let reclaimed_at_overwrite =
            LocalElementOwners::of(f, &seeds, callees, tables.lent_arrays, &clean_temps);
        Self {
            awaited: values.awaited,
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

/// The names whose value leaves the body, and how the walk may follow each.
pub(super) struct LeavingNames {
    /// The names the body only indexes or measures, and the ones it stores into again.
    pub(super) index_only: IndexOnlyLocals,
    /// The names whose objects a releasing array holds.
    pub(super) placed_in_slots: HashSet<LocalId>,
    /// Every name given away, and the doors it leaves by. A value one of them gave
    /// away is read by its new holder: no store may release it.
    pub(super) moved: MovedLocals,
}

impl LeavingNames {
    pub(super) fn of(
        f: &HirFunction,
        tables: &ProgramTables<'_>,
        elements: &ElementOwners<'_>,
    ) -> Self {
        let results = tables.callee_returns();
        let index_only = IndexOnlyLocals::of(&f.body);
        let placed_in_slots = names_placed_in_slots(f, &elements.locals, results);

        let doors = tables.departure_doors(Some(&placed_in_slots));
        let mut moved = tables.moved_locals(f, index_only.rebound(), doors);
        let taken_along = withheld_through_results(&f.body, results, &moved.all);
        moved.all.extend(taken_along.withheld);
        moved.flaggable.extend(taken_along.joinable);

        Self {
            index_only,
            placed_in_slots,
            moved,
        }
    }
}

/// What a store into a local releases of the value it displaces.
pub(super) struct StoreReleases {
    /// The names that start at null and own what a store gives them.
    pub(super) null_starts: NullStarts,
    /// The names whose every store releases what it displaces.
    pub(super) at_every_store: HashSet<LocalId>,
    /// The single stores that release what they displace, for a name some other
    /// store may not.
    pub(super) at_these_stores: HashSet<HirNodeId>,
    /// The names lent to tasks that may run past a raise, with what is known of each.
    pub(super) lent_to_tasks: HashMap<LocalId, LaunchJoins>,
    /// Those whose displaced value is released once the tasks are joined.
    pub(super) after_the_tasks: HashSet<LocalId>,
    /// Who holds what was read out of the values the names hold.
    pub(super) held_parts: HeldParts,
}

impl StoreReleases {
    pub(super) fn of(
        f: &HirFunction,
        tables: &ProgramTables<'_>,
        moved_out: &HashSet<LocalId>,
    ) -> Self {
        let callees = tables.callee_returns();
        let types = tables.reclaimable_types();
        let null_starts = NullStarts::of(f, callees, types);
        let lent_to_joined_tasks = f.locals_lent_to_joined_tasks();

        let reclaim = ReclaimInputs {
            callees,
            moved_out,
            types,
            null_starts: &null_starts,
        };
        Self {
            at_every_store: reclaim.eligible_reassigned_locals(f),
            at_these_stores: reclaim.flow_extra_sites(f),
            after_the_tasks: reclaim.eligible_after_tasks(f, &lent_to_joined_tasks),
            held_parts: held_parts(f, callees),
            null_starts,
            lent_to_tasks: f.locals_lent_to_tasks(),
        }
    }
}

/// Which names the exits release, and what stands each of the others down.
pub(super) struct ExitReleases {
    /// The names a `drop` of the body releases.
    pub(super) dropped_by_hand: DroppedLocals,
    /// The names given away on some paths only, each answered by a flag.
    pub(super) drop_flags: DropFlags,
    /// The names the frame owns until they leave their block.
    pub(super) departing: DepartingLocals,
    /// The names whose value may leave the body, when a loop can mix two storages.
    pub(super) leaving_values: Option<LeavingValues>,
    /// The ledger the walk files into, the names released elsewhere already withheld.
    pub(super) ledger: ReleaseLedger<Backed, ReleasePlan, Withheld>,
}

impl ExitReleases {
    pub(super) fn of(
        f: &HirFunction,
        tables: &ProgramTables<'_>,
        leaving: &LeavingNames,
        null_starts: &NullStarts,
    ) -> Self {
        let results = tables.callee_returns();
        let retention = tables.exit_retention;
        let moved_out = &leaving.moved.all;
        let withheld = withheld_by_name(f, moved_out, retention.facts, tables.raw_index_fns);

        let dropped_by_hand = DroppedLocals::in_body(&f.body);
        let drop_flags = DropFlags::planned(
            f,
            FlagInputs {
                doors: tables.departure_doors(Some(&leaving.placed_in_slots)),
                door_counts: &leaving.moved.doors,
                results,
                types: tables.reclaimable_types(),
                null_starts,
                departures: Departures {
                    all: moved_out,
                    flaggable: &leaving.moved.flaggable,
                },
                withheld: &withheld,
            },
        );
        let departing = DepartingLocals::of(
            f,
            DepartingInputs {
                moved_out,
                rebound: leaving.index_only.rebound(),
                flags: &drop_flags,
                dropped: &dropped_by_hand,
                results,
                facts: retention.facts,
            },
        );

        let released_elsewhere = withheld.iter().map(|(local, _)| *local);
        let leaving_values = LeavingValues::of(
            f,
            moved_out.iter().copied().chain(released_elsewhere),
            retention,
        );
        let still_withheld =
            departing.without_departing_moves(drop_flags.settle_withheld(withheld));
        Self {
            ledger: withheld_ledger(f, &still_withheld),
            dropped_by_hand,
            drop_flags,
            departing,
            leaving_values,
        }
    }
}

/// The names that stand for a value another name holds.
pub(super) struct SharedNames {
    /// The aliases that took no share, and owe no release for it.
    pub(super) net_zero_pairs: HashSet<LocalId>,
    /// What each of those aliases reads through.
    pub(super) net_zero_sources: Reach<LocalId>,
    /// The handle each `Shared<T>` alias took its share from.
    pub(super) shared_roots: HashMap<LocalId, LocalId>,
    /// The `match` binders the payload was handed to.
    pub(super) owning_binders: HashSet<LocalId>,
    /// Which names name storage another local owns.
    pub(super) borrow_aliases: Reach<LocalId>,
}

impl SharedNames {
    pub(super) fn of(
        f: &HirFunction,
        tables: &ProgramTables,
        local_tys: &HashMap<LocalId, HirType>,
        rebound: &HashSet<LocalId>,
    ) -> Self {
        let named_by = |value: &HirExpr| tables.locals_lent_to_a_name(value);
        let net_zero_pairs = f.locals_stamped(|local| local.refcount_pair_is_net_zero);
        let owning_binders = f.binders_owning_their_payload();
        Self {
            net_zero_sources: net_zero_alias::sources_of(f, &net_zero_pairs),
            shared_roots: shared_alias_roots(f, local_tys, &net_zero_pairs, rebound),
            borrow_aliases: borrow_alias::of_pattern_binders(&f.body, &owning_binders, &named_by),
            net_zero_pairs,
            owning_binders,
        }
    }
}
