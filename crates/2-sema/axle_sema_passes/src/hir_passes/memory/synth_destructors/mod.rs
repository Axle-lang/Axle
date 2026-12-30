//! Synthesise a destructor for every class that owns heap-backed fields but
//! declares no explicit `drop()`.
//!
//! Without it a class like the pure-Axle `HashMap` (three `new T[n]` field
//! buffers) leaks them on destruction: `hir_passes::memory::drop_insertion` releases only
//! *local* bindings, never a class's own fields, and the destructor registry
//! ([`axle_hir::query::indices::TypeIndices`]) is otherwise populated solely from explicit
//! `destructor` blocks.
//!
//! Pipeline role: AST→HIR is complete and the naming table is frozen. Appending a
//! `Destructor`-kind [`HirFunction`] mints a fresh `FunctionId` (`= len`), so no
//! existing id shifts. A row at the head of the pre-check table: escape/arena promotion
//! and the drop passes read the registry, and codegen invokes the registered dtor
//! on the refcount→0 / stack-drop paths.
//!
//! Scope: every owned-field shape that leaks otherwise — `T[]` (`FreeArray`),
//! `HeapShared<T>` (`RefcountDec`), single-object `HeapOwned<T>` (dtor-then-`free`)
//! and `HeapWeak<T>` (`WeakDec`, without which the parent's weak slot never reaches
//! zero and the cycle-break a `Weak` edge provides never reclaims the block) and
//! an enum-typed field whose payload owns a resource (`EnumPayload`, released by
//! tag over a bound copy). Every such field gets its teardown as a candidate; the
//! one field plan `drop_insertion` solves once the transforms have run keeps the
//! candidates it proves have no second holder ([`enum_teardown`]).
//!
//! Inheritance follows the derived-before-base chain: a destructor (synthesised
//! or explicit) releases the class's **own** fields only, then invokes the
//! nearest ancestor destructor on the same pointer (`StackDtor` — dtor-only, no
//! free).
//!
//! A subclass with no owned fields still gets a chain-only destructor when an
//! ancestor has one, so a base `drop()` always runs for derived instances. The
//! other way round, a base whose subclass has something to release gets one too,
//! and a function that asks an object which of the two it is ([`runtime_class`]):
//! an owner typed by the base may hold either. An
//! explicit destructor keeps its user body as written (the registry forbids two
//! dtors per class) and gains a tail after it ([`explicit_tail`]): the release
//! of every owned field the body leaves alone, then the chain statement.

use std::collections::{HashMap, HashSet};

use axle_hir_core::ids::{CrateId, TypeId};

use axle_hir::program::{HirProgram, HirTypeDef};

use crate::hir_analyses::ffi_string_ownership::OwnedStringFacts;
use crate::hir_passes::memory::slot_tables::SlotTables;

pub(crate) mod enum_teardown;
mod explicit_tail;
pub(crate) mod field_cleanup;
pub(crate) mod field_payloads;
pub(crate) mod owned_string_fields;
mod plan;
mod runtime_class;
pub(crate) mod shared_slots;
mod stamp;
mod teardown_set;

use explicit_tail::ExplicitTail;
use plan::{plan_for_class, DtorFacts, DtorPlan};
use runtime_class::TeardownByRuntimeClass;
use stamp::stamp_dtor_origins;
use teardown_set::TeardownSet;

/// Map every class to the crate it belongs to, inferred from any
/// function whose kind is bound to that class (`Method` / `StaticMethod`
/// / `Constructor` / `Destructor`). First binding wins (matching a linear
/// `find`); a class with no such function is absent and falls back to
/// [`CrateId::ROOT`] at the read site.
///
/// Built once — O(functions) — so the per-class crate lookup during plan
/// synthesis stays O(1).
fn class_crate_map(program: &HirProgram) -> HashMap<TypeId, CrateId> {
    let mut map: HashMap<TypeId, CrateId> = HashMap::new();
    for f in &program.functions {
        if let Some(class) = f.kind.class() {
            map.entry(class).or_insert(f.crate_id);
        }
    }
    map
}

/// Append a synthesised destructor to every class that owns heap
/// fields (or inherits a destructor to chain to) and has no explicit
/// one, and append its tail to every explicit destructor.
/// See the module docs.
///
/// Every decision is taken under a shared borrow, before the first function is
/// pushed: which types end with a destructor ([`TeardownSet`]), the plan of
/// each synthesised one, and the tail each explicit one gains.
pub(crate) fn run(program: &mut HirProgram) {
    let string_facts = OwnedStringFacts::build(program);
    let payloads = field_payloads::decide(program, &string_facts);
    let teardowns = TeardownSet::of(program, &payloads.owned_strings);
    let class_to_crate = class_crate_map(program);
    let crate_of = |class| class_to_crate.get(&class).copied().unwrap_or(CrateId::ROOT);
    let by_runtime_class = TeardownByRuntimeClass::of_program(program, &teardowns, crate_of);
    let (plans, tails) = {
        // A `Trait[]` field releases its slots through the trait's run-time
        // dispatch, and the element type alone (`User(id)`) cannot tell such a
        // slot from a class slot.
        let trait_ids = program.type_ids_where(|def| matches!(def, HirTypeDef::Trait { .. }));
        let facts = DtorFacts {
            explicit: teardowns.explicit(),
            slots: SlotTables {
                destructors: teardowns.all(),
                traits: &trait_ids,
                types: &program.types,
                handle_classes: &program.stdlib_handle_classes,
            },
            owned_string: &program.owned_string_array_fields,
            owned_strings: &payloads.owned_strings,
            shared_slots: &payloads.shared_slots,
        };
        let plans = synthesis_plans(program, &teardowns, &facts, crate_of);
        let tails = ExplicitTail::of_program(program, &teardowns, &facts, string_facts.ownership());
        (plans, tails)
    };
    program.set_field_payloads(payloads);
    // What the stamp reads to tell a synth-only destructor from a user one.
    let synthesised: HashSet<TypeId> = plans.iter().map(|plan| plan.class_id).collect();

    if !(plans.is_empty() && tails.is_empty()) {
        let mut ids = program.take_node_id_allocator();
        for tail in tails {
            tail.append(program, &mut ids);
        }
        for plan in plans {
            program.push_function(plan.into_function(&mut ids));
        }
        let mut class_teardown_fns = HashMap::with_capacity(by_runtime_class.len());
        for teardown in by_runtime_class {
            let class = teardown.class;
            let function = program.push_function(teardown.into_function(&mut ids));
            class_teardown_fns.insert(class, function);
        }
        program.set_class_teardown_fns(class_teardown_fns);
        program.restore_node_id_allocator(ids);
    }
    stamp_dtor_origins(program, &synthesised);
}

/// The plan of every destructor this run synthesises.
///
/// A class or struct still waiting for its type arguments gets none: it is never
/// a value, and its fields are typed over parameters no teardown can release.
fn synthesis_plans(
    program: &HirProgram,
    teardowns: &TeardownSet,
    facts: &DtorFacts<'_>,
    crate_of: impl Fn(TypeId) -> CrateId,
) -> Vec<DtorPlan> {
    program
        .types
        .iter()
        .filter(|(tid, _)| !program.is_open_generic(*tid))
        .filter_map(|(tid, def)| {
            let own_from = teardowns.own_fields_from(*tid);
            let chain_base = teardowns.nearest_base_with_destructor(*tid);
            let mut plan = plan_for_class(facts, *tid, def, own_from, chain_base)?;
            plan.crate_id = crate_of(*tid);
            Some(plan)
        })
        .collect()
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
