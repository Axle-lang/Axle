//! Synthesise a destructor for every class that owns heap-backed fields but
//! declares no explicit `drop()`.
//!
//! Without it a class like the pure-Axle `HashMap` (three `new T[n]` field
//! buffers) leaks them on destruction: `hir_passes::memory::drop_insertion` releases only
//! *local* bindings, never a class's own fields, and the destructor registry
//! ([`axle_hir::TypeIndices`]) is otherwise populated solely from explicit
//! `destructor` blocks.
//!
//! Pipeline role: AST→HIR is complete and the naming table is frozen. Appending a
//! `Destructor`-kind [`HirFunction`] mints a fresh `FunctionId` (`= len`), so no
//! existing id shifts. Must run **before** `run_pre_check`: escape/arena promotion
//! and the drop passes read the registry, and codegen invokes the registered dtor
//! on the refcount→0 / stack-drop paths.
//!
//! Scope: every owned-field shape that leaks otherwise — `T[]` (`FreeArray`),
//! `HeapShared<T>` (`RefcountDec`), single-object `HeapOwned<T>` (dtor-then-`free`)
//! and `HeapWeak<T>` (`WeakDec`, without which the parent's weak slot never reaches
//! zero and the cycle-break a `Weak` edge provides never reclaims the block) and
//! an enum-typed field whose payload owns a resource (`EnumPayload`, released by
//! tag over a bound copy), admitted only for a field the displaced-value plan
//! proves has no second holder.
//!
//! Inheritance follows the derived-before-base chain: a destructor (synthesised
//! or explicit) releases the class's **own** fields only, then invokes the
//! nearest ancestor destructor on the same pointer (`StackDtor` — dtor-only, no
//! free).
//!
//! A subclass with no owned fields still gets a chain-only destructor when an
//! ancestor has one, so a base `drop()` always runs for derived instances. An
//! explicit destructor keeps its user body as written (the registry forbids two
//! dtors per class) and gains a tail after it ([`explicit_tail`]): the release
//! of every owned field the body leaves alone, then the chain statement.
//!
//! The enum fields whose payload a destructor releases are recorded on the
//! program ([`axle_hir::HirProgram::ownership_proofs.released_enum_fields`]): the claim the field
//! plan is held to once the transforms have run.

use std::collections::{HashMap, HashSet};

use axle_hir::{
    naming, CrateId, HirFunction, HirFunctionKind, HirParameter, HirProgram, HirType, HirTypeDef,
    ParamId, TypeId,
};

use axle_hir_facts::ownership::reclaim::CleanMoveIns;

use crate::hir_analyses::ffi_string_ownership::OwnedStringFacts;
use crate::hir_passes::memory::drop_insertion::program::callee_returns::ProgramCallees;
use crate::hir_passes::memory::drop_insertion::EnumFieldOwners;
use crate::hir_passes::LocalMinter;

pub(crate) mod enum_teardown;
mod explicit_tail;
pub(crate) mod field_cleanup;
pub(crate) mod owned_string_fields;
mod plan;
pub(crate) mod shared_slots;
mod stamp;
mod teardown_set;

use explicit_tail::ExplicitTail;
use plan::{build_body, plan_for_class, DtorFacts, DtorPlan};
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
    let owned_strings = owned_string_fields::owned_string_fields(program, &string_facts);
    let clean_move_ins = CleanMoveIns::of(program, string_facts.ownership());
    let enum_owners = EnumFieldOwners::of(
        program,
        string_facts.ownership(),
        &clean_move_ins,
        &owned_strings,
    );
    let teardowns = TeardownSet::of(program, &owned_strings);
    let (plans, tails) = {
        let trait_ids = trait_ids(program);
        let program_callees = ProgramCallees::of(program, string_facts.ownership());
        let shared_slots = shared_slots::fields_with_shared_slots(
            program,
            &clean_move_ins,
            program_callees.callees(),
        );
        let facts = DtorFacts {
            explicit: teardowns.explicit(),
            all_dtors: teardowns.all(),
            owned_string: &program.owned_string_array_fields,
            owned_strings: &owned_strings,
            trait_ids: &trait_ids,
            shared_slots: &shared_slots,
            enum_owners: &enum_owners,
            types: &program.types,
            handle_classes: &program.stdlib_handle_classes,
        };
        let plans = synthesis_plans(program, &teardowns, &facts);
        let tails = ExplicitTail::of_program(program, &teardowns, &facts, string_facts.ownership());
        (plans, tails)
    };
    // What the stamp reads to tell a synth-only destructor from a user one.
    let synthesised: HashSet<TypeId> = plans.iter().map(|plan| plan.class_id).collect();
    let mut released_enum_fields = program.ownership_proofs.released_enum_fields.clone();
    released_enum_fields.extend(plans.iter().flat_map(DtorPlan::released_enum_fields));
    released_enum_fields.extend(tails.iter().flat_map(ExplicitTail::released_enum_fields));
    program.set_released_enum_fields(released_enum_fields);

    if !(plans.is_empty() && tails.is_empty()) {
        let mut ids = program.take_node_id_allocator();
        for tail in tails {
            tail.append(program, &mut ids);
        }
        for plan in plans {
            // A synthesised destructor starts with no locals; those its release
            // statements bind are the only ones it has.
            let mut minter = LocalMinter::from_seed(0);
            let body = build_body(
                &mut ids,
                &mut minter,
                plan.class_id,
                plan.span,
                &plan.owned,
                plan.chain_base,
            );
            let mut destructor = HirFunction {
                name: naming::dtor_of(&plan.class_name),
                kind: HirFunctionKind::Destructor {
                    class: plan.class_id,
                    self_param: ParamId::new(0),
                },
                // The receiver crosses the ABI as a pointer, like every method and
                // explicit destructor: the `StackDtor` and refcount-drop call sites
                // pass the object pointer, so a by-value parameter would mis-decode
                // it and free garbage.
                params: vec![HirParameter::self_ptr(plan.class_id, plan.span)],
                return_type: HirType::Unit,
                body,
                span: plan.span,
                crate_id: plan.crate_id,
                ..Default::default()
            };
            minter.commit_to(&mut destructor);
            program.push_function(destructor);
        }
        program.restore_node_id_allocator(ids);
    }
    stamp_dtor_origins(program, &synthesised);
}

/// Every type that names a trait: a `dyn Trait[]` field releases its slots
/// through the trait's run-time dispatch, so the element type alone
/// (`User(id)`) cannot tell such a slot from a class slot.
fn trait_ids(program: &HirProgram) -> HashSet<TypeId> {
    program
        .types
        .iter()
        .filter(|(_, def)| matches!(def, HirTypeDef::Trait { .. }))
        .map(|(id, _)| *id)
        .collect()
}

/// The plan of every destructor this run synthesises.
///
/// An abstract instance gets none: like a template it is never a value, its
/// fields being typed over the enclosing template's parameters.
fn synthesis_plans(
    program: &HirProgram,
    teardowns: &TeardownSet,
    facts: &DtorFacts<'_>,
) -> Vec<DtorPlan> {
    let class_to_crate = class_crate_map(program);
    program
        .types
        .iter()
        .filter(|(tid, _)| !program.class_is_abstract_instance(*tid))
        .filter_map(|(tid, def)| {
            let own_from = teardowns.own_fields_from(*tid);
            let chain_base = teardowns.nearest_base_with_destructor(*tid);
            let mut plan = plan_for_class(facts, *tid, def, own_from, chain_base)?;
            plan.crate_id = class_to_crate.get(tid).copied().unwrap_or(CrateId::ROOT);
            Some(plan)
        })
        .collect()
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
