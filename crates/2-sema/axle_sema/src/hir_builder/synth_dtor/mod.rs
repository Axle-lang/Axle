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
//! zero and the cycle-break a `Weak` edge provides never reclaims the block).
//!
//! Inheritance follows the derived-before-base chain: a destructor (synthesised or
//! explicit) releases the class's **own** fields only, then invokes the nearest
//! ancestor destructor on the same pointer (`StackDtor` — dtor-only, no free). A
//! subclass with no owned fields still gets a chain-only destructor when an ancestor
//! has one, so a base `drop()` always runs for derived instances; an explicit
//! destructor keeps its user body as written (the registry forbids two dtors per
//! class) and the chain statement is appended after it.

use std::collections::{HashMap, HashSet};

use axle_common::limits;

use axle_hir::{
    naming, CrateId, HirFunction, HirFunctionKind, HirParameter, HirProgram, HirStmtKind, HirType,
    HirTypeDef, ParamId, TypeId,
};

use axle_hir_facts::ownership::retention::OwnershipFacts;

use axle_sema_kernel::dataflow;
use axle_sema_kernel::graph::chain::walk_chain;

pub(crate) mod field_cleanup;
pub(crate) mod owned_string_fields;
mod plan;
pub(crate) mod shared_slots;
mod stamp;

use field_cleanup::is_owned_heap_field;
use plan::{base_dtor_chain_stmt, build_body, plan_for_class, DtorFacts, DtorPlan};
use stamp::stamp_dtor_origins;

/// Map every class to the crate it belongs to, inferred from any
/// function whose kind is bound to that class (`Method` / `StaticMethod`
/// / `Constructor` / `Destructor`). First binding wins (matching a linear
/// `find`); a class with no such function is absent and falls back to
/// [`CrateId::ROOT`] at the read site. Built once — O(functions) — so the
/// per-class crate lookup during plan synthesis stays O(1).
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
/// one, and append the base-chain statement to explicit destructors.
/// See the module docs.
pub(crate) fn run(program: &mut HirProgram) {
    // Classes that already own an explicit destructor — must never gain
    // a second one (the registry asserts one dtor per class).
    let explicit: HashSet<TypeId> = program
        .functions
        .iter()
        .filter_map(|f| f.kind.destructor_class())
        .collect();

    // Which `string` fields hold an allocation this object owes a release for —
    // the one owning shape a field's *type* cannot answer. Computed before the
    // own-heap-field flag, which has to count them.
    let owned_strings = owned_string_fields::owned_string_fields(program);

    // Per-class base edge, flattened-layout length, and own-heap-field
    // flag, snapshotted so the chain walks below never re-borrow
    // `program.types`.
    let mut bases: HashMap<TypeId, Option<TypeId>> = HashMap::new();
    let mut fields_len: HashMap<TypeId, usize> = HashMap::new();
    let mut owns_heap: HashSet<TypeId> = HashSet::new();
    for (tid, def) in &program.types {
        // A struct joins on the same terms and with no base: it is a value, but a
        // field can hold an allocation, and going out of scope is the only moment
        // that becomes unreachable. Left out, its fields are an undecided leak.
        let (base, fields) = match def {
            HirTypeDef::Class { base, fields, .. } | HirTypeDef::Exception { base, fields, .. } => {
                (*base, fields)
            }
            HirTypeDef::Struct { fields, .. } => (None, fields),
            HirTypeDef::Trait { .. } | HirTypeDef::Enum { .. } | HirTypeDef::Alias { .. } => {
                continue;
            }
        };
        bases.insert(*tid, base);
        fields_len.insert(*tid, fields.len());
        let owns = fields
            .iter()
            .enumerate()
            .any(|(i, f)| is_owned_heap_field(&f.ty) || owned_strings.contains(&(*tid, i as u32)));
        if owns {
            owns_heap.insert(*tid);
        }
    }

    // A field holding a **value** whose own type owns heap storage makes this
    // type own it too, one level up (the inner value has no binding of its
    // own); closed to a fixpoint because the chain is unbounded. Separate from
    // `is_owned_heap_field`, which answers from the type alone — this answer
    // depends on the set being built, so it is built here rather than asked
    // circularly there.
    let value_fields: HashMap<TypeId, Vec<TypeId>> = program
        .types
        .iter()
        .filter_map(|(tid, def)| {
            let fields = match def {
                HirTypeDef::Struct { fields, .. }
                | HirTypeDef::Class { fields, .. }
                | HirTypeDef::Exception { fields, .. } => fields,
                HirTypeDef::Trait { .. } | HirTypeDef::Enum { .. } | HirTypeDef::Alias { .. } => {
                    return None;
                }
            };
            let held: Vec<TypeId> = fields
                .iter()
                .filter_map(|f| match &f.ty {
                    HirType::User(inner) => Some(*inner),
                    _ => None,
                })
                .collect();
            (!held.is_empty()).then_some((*tid, held))
        })
        .collect();
    // The kernel worklist over the inverted edge — held → container — so a
    // nested owned field reaches its outer class, and each class is enqueued
    // once whatever the field graph does.
    let mut holders: HashMap<TypeId, Vec<TypeId>> = HashMap::new();
    for (tid, held) in &value_fields {
        for h in held {
            holders.entry(*h).or_default().push(*tid);
        }
    }
    owns_heap.extend(
        dataflow::propagate(owns_heap.iter().map(|t| t.0), |n| {
            holders
                .get(&TypeId::new(n))
                .into_iter()
                .flatten()
                .map(|t| t.0)
        })
        .into_iter()
        .map(TypeId::new),
    );

    // Every class this run leaves with a destructor: the explicit set, every class
    // owning a heap field, and transitively every subclass (which needs a chain-only
    // dtor). Element classification must see the FULL set — `Inner[]` needs
    // `DtorThenFree(Inner)` before `Inner`'s dtor is on the program.
    let mut children: HashMap<TypeId, Vec<TypeId>> = HashMap::new();
    for (tid, base) in &bases {
        if let Some(b) = base {
            children.entry(*b).or_default().push(*tid);
        }
    }
    let all_dtors: HashSet<TypeId> =
        dataflow::propagate(explicit.union(&owns_heap).map(|t| t.0), |n| {
            children
                .get(&TypeId::new(n))
                .into_iter()
                .flatten()
                .map(|t| t.0)
        })
        .into_iter()
        .map(TypeId::new)
        .collect();

    // The chain target of a class's destructor: its nearest ancestor with (or
    // receiving this run) a destructor. The kernel walk's two cuts lose no
    // ancestor — a cycle closes only once its whole membership is visited, and
    // a chain past the depth cap is read downstream as a too-deep prefix.
    let nearest_dtor_base = |tid: TypeId| -> Option<TypeId> {
        walk_chain(tid, limits::MAX_INHERITANCE_DEPTH as u32, |t| {
            bases.get(&t).copied().flatten()
        })
        .beyond_start()
        .iter()
        .copied()
        .find(|b| all_dtors.contains(b))
    };

    // `(class, field index)` of every collection backing `string[]` field
    // that owns its elements — stamped at instantiation, read here to
    // classify the field as `FreeString`. Cloned so the plan build below can
    // borrow `program.types` immutably in the same expression.
    let owned_string = program.owned_string_array_fields.clone();

    // Class → crate map, built once so each plan's crate lookup is O(1)
    // instead of a full `program.functions` scan per class.
    let class_to_crate = class_crate_map(program);

    // A `dyn Trait[]` field releases its slots through the trait's run-time
    // dispatch; the element type alone (`User(id)`) cannot tell a trait from a
    // class, so the trait set travels with the facts.
    let trait_ids: HashSet<TypeId> = program
        .types
        .iter()
        .filter(|(_, def)| matches!(def, HirTypeDef::Trait { .. }))
        .map(|(id, _)| *id)
        .collect();

    let shared_slots =
        shared_slots::fields_with_shared_slots(program, &OwnershipFacts::build(program));

    let facts = DtorFacts {
        explicit: &explicit,
        all_dtors: &all_dtors,
        owned_string: &owned_string,
        owned_strings: &owned_strings,
        trait_ids: &trait_ids,
        shared_slots: &shared_slots,
        types: &program.types,
        handle_classes: &program.stdlib_handle_classes,
    };
    // Snapshot the synthesis plan under a shared borrow before the
    // mutable `push_function` calls.
    let plans: Vec<DtorPlan> = program
        .types
        .iter()
        .filter_map(|(tid, def)| {
            // Like a template, an abstract instance is never a value: its
            // fields are typed over the enclosing template's parameters.
            if program.class_is_abstract_instance(*tid) {
                return None;
            }
            let base = bases.get(tid).copied().flatten();
            let own_from = base.and_then(|b| fields_len.get(&b).copied()).unwrap_or(0);
            let chain_base = nearest_dtor_base(*tid);
            let mut plan = plan_for_class(&facts, *tid, def, own_from, chain_base)?;
            plan.crate_id = class_to_crate.get(tid).copied().unwrap_or(CrateId::ROOT);
            Some(plan)
        })
        .collect();

    // An explicit destructor joins the same chain: its body gains the base-dtor
    // call as its final statement, so a subclass `drop()` does not skip the
    // ancestor teardown. Idempotent — an already-chained body is left untouched.
    let chained_explicit: Vec<(usize, TypeId)> = program
        .functions
        .iter()
        .enumerate()
        .filter_map(|(i, f)| {
            let class = f.kind.destructor_class()?;
            let base = nearest_dtor_base(class)?;
            let tail_already_chains = f.body.stmts.last().is_some_and(
                |s| matches!(&s.kind, HirStmtKind::StackDtor { class: c, .. } if *c == base),
            );
            (!tail_already_chains).then_some((i, base))
        })
        .collect();

    // The classes this run appends a destructor for — the input the stamp
    // reads to tell a synth-only dtor from a user one. Collected before the
    // early return so it is authoritative whenever any plan exists, and before
    // the loop below consumes `plans`.
    let synthesised: HashSet<TypeId> = plans.iter().map(|p| p.class_id).collect();

    if plans.is_empty() && chained_explicit.is_empty() {
        stamp_dtor_origins(program, &synthesised);
        return;
    }

    let mut ids = program.take_node_id_allocator();
    for (idx, base) in chained_explicit {
        let f = &mut program.functions[idx];
        let HirFunctionKind::Destructor { class, self_param } = f.kind else {
            continue;
        };
        let stmt = base_dtor_chain_stmt(&mut ids, class, self_param, base, f.span);
        f.body.stmts.push(stmt);
    }
    for plan in plans {
        let body = build_body(
            &mut ids,
            plan.class_id,
            plan.span,
            &plan.owned,
            plan.chain_base,
        );
        let f = HirFunction {
            name: naming::dtor_of(&plan.class_name),
            kind: HirFunctionKind::Destructor {
                class: plan.class_id,
                self_param: ParamId::new(0),
            },
            // The receiver crosses the ABI as a pointer, like every
            // method / explicit destructor: the StackDtor /
            // refcount-drop call sites pass the object pointer, so a
            // by-value param would mis-decode it and free garbage.
            params: vec![HirParameter::self_ptr(plan.class_id, plan.span)],
            return_type: HirType::Unit,
            body,
            span: plan.span,
            crate_id: plan.crate_id,
            ..Default::default()
        };
        program.push_function(f);
    }
    program.restore_node_id_allocator(ids);
    stamp_dtor_origins(program, &synthesised);
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
