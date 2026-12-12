//! The pass body: seeds the classes that cross threads, closes them over the
//! field graph, and stamps every other class's refcount nodes as plain.

use std::collections::{HashMap, HashSet};

use axle_hir_core::ids::TypeId;

use axle_hir::program::HirProgram;

use axle_sema_decisions::recording;
use axle_sema_facts::ownership::retention::OwnershipFacts;

use super::seed::{self, EscapeSeeds};
use super::stamp;

/// Compute the per-class thread-local set, stamp it onto every refcount
/// node ([`stamp::stamp_atomicity`]), and store the raw set on
/// [`HirProgram::thread_local_shared_classes`] for the few node-less
/// call sites. Idempotent: recomputed from scratch each run.
pub(crate) fn run(program: &mut HirProgram) {
    let ownership = OwnershipFacts::build(program);

    let mut seeds = EscapeSeeds::for_program(program);
    seed::seed_spawn_sites(program, &ownership, &mut seeds);
    seed::seed_native_functions(program, &mut seeds);
    seed::close_over_field_graph(program, &mut seeds);

    let universe = stamp::collect_universe(program);
    let thread_local: HashSet<TypeId> = universe.difference(&seeds.escaping).copied().collect();

    // The sentences are only worded for a journal that is being kept.
    let escape_causes: HashMap<TypeId, String> = if recording() {
        seeds
            .causes
            .iter()
            .map(|(class, cause)| (*class, cause.describe(program, *class)))
            .collect()
    } else {
        HashMap::new()
    };

    stamp::stamp_atomicity(program, &thread_local, &escape_causes);
    program.set_thread_local_shared_classes(thread_local);
}
