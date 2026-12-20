//! Trait-graph reachability over the type table — which traits a class or a
//! trait pulls in through `extends`.
//!
//! Slice-based where a late checker holds only the bare type table, and shared
//! by conformance, the vtable build and assignability, so every reader takes the
//! same set. Entry: a type table (or a program). Exit: a membership answer or
//! the closure in visit order, each trait once.

use axle_hir_core::ids::TypeId;

use axle_hir_core::ty::hierarchy::{walk_ordered, Order};

use crate::program::{HirProgram, HirTypeDef};

/// `true` iff `class_id` (or any base class) declares `iface`,
/// walking transitively through `trait … extends …` chains.
///
/// Slice-based form — the single source of truth shared by
/// [`HirProgram::class_declares_trait`] and the late sema checkers that
/// hold only the bare `&[(TypeId, HirTypeDef)]` type table. The class
/// `base` chain is depth-capped by `axle_common::limits::MAX_INHERITANCE_DEPTH`
/// against a malformed cyclic HIR; the trait `extends` graph terminates
/// by visited-set in [`trait_chain_reaches`], matching
/// [`collect_trait_closure`] so the two never disagree on trait reachability.
pub fn class_declares_trait(
    types: &[(TypeId, HirTypeDef)],
    class_id: TypeId,
    iface: TypeId,
) -> bool {
    let def = |id: TypeId| types.get(id.0 as usize).map(|(_, d)| d);
    let mut cur = Some(class_id);
    for _ in 0..axle_common::limits::MAX_INHERITANCE_DEPTH {
        let Some(class) = cur else { return false };
        let Some(
            HirTypeDef::Class { traits, base, .. } | HirTypeDef::Exception { traits, base, .. },
        ) = def(class)
        else {
            return false;
        };
        if traits.iter().any(|&i| trait_chain_reaches(types, i, iface)) {
            return true;
        }
        cur = *base;
    }
    false
}

/// `true` iff walking `extends` from trait `start` reaches
/// `target` (reflexive). Slice-based companion to [`class_declares_trait`].
///
/// Termination is by visited-set, matching [`collect_trait_closure`]
/// exactly: the two MUST agree on which traits a starting trait reaches,
/// or assignability/bound-checking (this) and conformance/vtable-build
/// (the closure) disagree about "declares I" — a silent miscompile. A
/// depth counter would diverge on a *wide* closure (`trait I : A, B, C, …`
/// with >`MAX_INHERITANCE_DEPTH` parents), abandoning it mid-way; the
/// visited-set is complete and still terminates on a cyclic graph (each
/// trait is pushed once).
pub fn trait_chain_reaches(types: &[(TypeId, HirTypeDef)], start: TypeId, target: TypeId) -> bool {
    let mut stack = vec![start];
    let mut visited: Vec<TypeId> = Vec::new();
    while let Some(i) = stack.pop() {
        if i == target {
            return true;
        }
        if visited.contains(&i) {
            continue;
        }
        visited.push(i);
        if let Some(HirTypeDef::Trait { extends, .. }) = types.get(i.0 as usize).map(|(_, d)| d) {
            stack.extend_from_slice(extends);
        }
    }
    false
}

/// Collect `start` and every trait reachable from it through `extends`
/// into `out` (visit order, each trait once) — the single source of truth
/// shared by sema's conformance check (`hir_checks::trait_conformance`)
/// and its trait-vtable build (`hir_analyses::trait_dispatch_rows`).
///
/// Both passes must agree on exactly which traits a starting trait pulls
/// in transitively: conformance decides which contract methods a class
/// must provide, and the vtable build emits one dispatch row per
/// `(trait, class)` pair over the same set. A divergence is a silent
/// miscompile — conformance accepts a class while the vtable omits a row,
/// leaving codegen's per-row `switch` short of a dispatch line and
/// indexing out of bounds. Funnelling both through this one function
/// makes the divergence unrepresentable.
///
/// `out` doubles as the visited set: a trait already collected is skipped
/// *before* its parents are pushed, so a cyclic `extends` graph
/// (`trait A : B` / `trait B : A`) drains the stack instead of re-feeding
/// it forever. The traversal is unbounded on purpose — a *wide* closure
/// (`trait I : A, B, C, …` with many direct parents) is collected in
/// full, where a depth-counter cap would abandon it mid-way and silently
/// drop contract methods (a false-negative E0026, a missing dispatch row).
pub fn collect_trait_closure(program: &HirProgram, start: TypeId, out: &mut Vec<TypeId>) {
    // LIFO, the order the readers resolve a name in: the last-named supertype
    // wins. `walk_ordered` owns the visited set that ends a cycle; the `contains`
    // below is the *other* dedup — `out` accumulates one entry per implemented
    // trait, and a trait reached from two of them belongs in the list once.
    let order = walk_ordered([start], Order::Depth, |i| match program.type_def(i) {
        HirTypeDef::Trait { extends, .. } => extends.clone(),
        // Only a trait carries `extends`; every other definition ends the walk.
        HirTypeDef::Struct { .. }
        | HirTypeDef::Class { .. }
        | HirTypeDef::Exception { .. }
        | HirTypeDef::Enum { .. }
        | HirTypeDef::Alias { .. } => Vec::new(),
    });
    for i in order {
        if matches!(program.type_def(i), HirTypeDef::Trait { .. }) && !out.contains(&i) {
            out.push(i);
        }
    }
}
