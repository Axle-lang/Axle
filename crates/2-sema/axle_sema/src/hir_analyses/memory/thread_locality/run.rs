//! The pass body: seeds the classes that cross threads, closes them over the
//! field graph, and stamps every other class's refcount nodes as plain.

use std::collections::HashSet;

use axle_hir::{HirProgram, TypeId};

use axle_hir_facts::ownership::retention::OwnershipFacts;

use super::{seed, stamp};

/// Compute the per-class thread-local set, stamp it onto every refcount
/// node ([`stamp::stamp_atomicity`]), and store the raw set on
/// [`HirProgram::thread_local_shared_classes`] for the few node-less
/// call sites. Idempotent: recomputed from scratch each run.
pub(crate) fn run(program: &mut HirProgram) {
    let ownership = OwnershipFacts::build(program);

    let mut escaping: HashSet<TypeId> = HashSet::new();
    let mut reachable: HashSet<TypeId> = HashSet::new();
    let mut worklist: Vec<TypeId> = Vec::new();

    seed::seed_spawn_sites(
        program,
        &ownership,
        &mut escaping,
        &mut reachable,
        &mut worklist,
    );
    seed::seed_native_functions(program, &mut escaping, &mut reachable, &mut worklist);
    seed::close_over_field_graph(program, &mut escaping, &mut reachable, &mut worklist);

    let universe = stamp::collect_universe(program);
    let thread_local: HashSet<TypeId> = universe.difference(&escaping).copied().collect();

    stamp::stamp_atomicity(program, &thread_local);
    program.thread_local_shared_classes = thread_local;
}
