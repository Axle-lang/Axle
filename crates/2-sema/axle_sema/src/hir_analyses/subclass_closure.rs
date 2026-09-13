//! Subclass closure — per-class list of every concrete class that
//! `extends` it (transitively), including the class itself.
//!
//! Drives codegen's exception dispatch: a `catch e : Expected` clause
//! must match every class whose `base` chain reaches `Expected`.
//! Resolving that per catch arm by re-walking `program.types` would be
//! O(N×K) for N classes and K catches. The closure is shape-stable
//! once the type table is finalised, so it is computed once here and
//! codegen reads `program.subclass_closure` by lookup.
//!
//! # Order
//!
//! Each entry `subclass_closure[parent]` starts with `parent` itself,
//! then every subclass in declaration order (the same order
//! `program.types` iterates). This `iter::once(expected).chain(
//! program.types.iter()…)` ordering is what the dispatch IR relies on.

use std::collections::HashMap;

use axle_hir::{HirProgram, HirTypeDef, TypeId};

use axle_sema_kernel::dataflow;

/// Fill `program.subclass_closure` with one entry per class TypeId.
/// Idempotent: clears the map first so repeated runs don't accumulate.
pub(crate) fn run(program: &mut HirProgram) {
    program.subclass_closure.clear();
    let class_ids: Vec<TypeId> = program
        .types
        .iter()
        .filter_map(|(id, def)| matches!(def, HirTypeDef::Exception { .. }).then_some(*id))
        .collect();

    // Inverse `base` edges: `children[b]` = classes whose direct base is `b`.
    // Built once (O(N)) so the transitive descendants of each parent come
    // from a worklist reachability instead of re-walking every `sub`'s base
    // chain per (sub, parent) pair.
    let mut children: HashMap<u32, Vec<u32>> = HashMap::new();
    for (id, def) in program.types.iter() {
        if let HirTypeDef::Exception { base: Some(b), .. } = def {
            children.entry(b.0).or_default().push(id.0);
        }
    }

    let mut closure: HashMap<TypeId, Vec<TypeId>> = HashMap::with_capacity(class_ids.len());
    for parent in &class_ids {
        // Transitive descendants of `parent` (includes `parent` as the seed).
        let descendants = dataflow::propagate([parent.0], |n| {
            children.get(&n).cloned().unwrap_or_default()
        });
        // Emit `parent` first, then every descendant in `program.types`
        // declaration order — the exact ordering the dispatch IR relies on.
        let mut ids: Vec<TypeId> = vec![*parent];
        ids.extend(
            class_ids
                .iter()
                .copied()
                .filter(|sub| sub != parent && descendants.contains(&sub.0)),
        );
        closure.insert(*parent, ids);
    }
    program.subclass_closure = closure;
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir::{HirProgram, HirTypeDef, TypeId};

    use super::*;

    // The closure now indexes the exception hierarchy (catch dispatch),
    // so the fixtures build `HirTypeDef::Exception` — a plain class is
    // never caught and never enters the closure.
    fn exc(name: &str, base: Option<TypeId>) -> HirTypeDef {
        HirTypeDef::Exception {
            name: name.into(),
            base,
            traits: Vec::new(),
            fields: Vec::new(),
            methods: Vec::new(),
            span: Span::dummy(),
        }
    }

    #[test]
    fn flat_exception_lists_itself() {
        let mut p = HirProgram::new();
        let a = p.push_type(exc("A", None));
        run(&mut p);
        assert_eq!(p.subclass_closure[&a], vec![a]);
    }

    #[test]
    fn subclass_in_declaration_order() {
        let mut p = HirProgram::new();
        let a = p.push_type(exc("A", None));
        let b = p.push_type(exc("B", Some(a)));
        let c = p.push_type(exc("C", Some(a)));
        run(&mut p);
        assert_eq!(p.subclass_closure[&a], vec![a, b, c]);
        assert_eq!(p.subclass_closure[&b], vec![b]);
    }

    #[test]
    fn transitive_chain_collected() {
        let mut p = HirProgram::new();
        let a = p.push_type(exc("A", None));
        let b = p.push_type(exc("B", Some(a)));
        let c = p.push_type(exc("C", Some(b)));
        run(&mut p);
        assert_eq!(p.subclass_closure[&a], vec![a, b, c]);
        assert_eq!(p.subclass_closure[&b], vec![b, c]);
        assert_eq!(p.subclass_closure[&c], vec![c]);
    }
}
