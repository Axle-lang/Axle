//! The program-wide lookup tables `call_effects` reads at every call: which
//! ranks each `catch` clause covers, and which constructor an allocation runs.
//!
//! Entry invariant: `error_numbering` has numbered `HirProgram::errors`. Each
//! table is built once from the whole program, before any body is walked
//! mutably.

use std::collections::HashMap;

use axle_hir_core::ids::{FunctionId, TypeId};
use axle_hir_core::verdict::ErrorMask;

use axle_hir::program::HirProgram;

/// For every exception class the program numbered, the ranks a
/// `catch e : Class` clause covers: the class itself and every class whose base
/// chain reaches it.
///
/// Read off the base chains rather than `HirProgram::catch_closure`, which is
/// stamped by `subclass_closure` further down the schedule and answers only the
/// class itself until then. The two describe the same relation — codegen tests
/// the closure, this pass the chain — so a clause here and a comparison there
/// accept the same classes.
///
/// The class domain is `HirProgram::errors`: `error_numbering` numbers every
/// exception class, so a clause naming one always finds its entry. A clause
/// naming an unnumbered type covers nothing here, which keeps its callee's
/// failure visible rather than swallowing it.
pub(super) fn catch_ranks(program: &HirProgram) -> HashMap<TypeId, ErrorMask> {
    let mut covered: HashMap<TypeId, ErrorMask> = HashMap::new();
    for rank in 0..program.errors.len() as u32 {
        let Some(class) = program.errors.class_at(rank) else {
            continue;
        };
        for ancestor in program.base_chain(class) {
            covered.entry(ancestor).or_default().insert(rank);
        }
    }
    covered
}

/// The constructor an allocation of each class runs when its site stamped none:
/// the class's own, or the nearest ancestor's — the walk codegen's
/// `resolve_ctor` makes — so a subclass that declares no constructor is not read
/// as one that runs no body.
pub(super) fn inherited_ctors(program: &HirProgram) -> HashMap<TypeId, FunctionId> {
    let own = program.ctor_fid_by_class();
    program
        .types
        .iter()
        .filter_map(|(class, _)| {
            program
                .base_chain(*class)
                .find_map(|ancestor| own.get(&ancestor).copied())
                .map(|ctor| (*class, ctor))
        })
        .collect()
}

/// Each stdlib handle class's nominated native constructor — the body a
/// `new` of that class runs, which no constructor index names.
pub(super) fn handle_ctors(program: &HirProgram) -> HashMap<TypeId, FunctionId> {
    program
        .types
        .iter()
        .filter_map(|(class, def)| {
            def.class_facts()
                .and_then(|facts| facts.handle_ctor)
                .map(|ctor| (*class, ctor))
        })
        .collect()
}
