//! Inheritance closure — for every inheritable type, the types that inherit
//! from it.
//!
//! ## Why it is derived once
//!
//! Resolving either relation per use site by re-walking `program.types` is
//! O(N×K) for N types and K sites; the relation is shape-stable once the type
//! table is finalised, so it is derived once here and read by lookup.
//!
//! ## One scan, two stamps
//!
//! Both stamps come from the single inverse-`base` index
//! ([`inverse_base_edges`]) built in one scan, then filtered two ways — the
//! closure is the same, the inclusion differs:
//!
//! - **Exceptions** → [`HirProgram::subclass_closure`], read back through
//!   [`HirProgram::catch_closure`] by codegen's catch dispatch, spelled
//!   **inclusive** (`E` first, then its descendants): a `catch E` must catch
//!   every subclass.
//! - **Classes** → [`axle_hir::program::ClassFacts::descendants`], the set an
//!   `x is Class` test accepts on top of the target itself, spelled **strict**
//!   (descendants only): the target is already exact.
//!
//! The closure descends in `TypeId` order, so a type's descendants are collected
//! once their own parents have been, and the set is deterministic run to run.
//! Both stamps are written wholesale, so a rerun over an unchanged table
//! reproduces them exactly.
//!
//! Entry: a finalised type table. Exit: the two stamps above.

use std::collections::{HashMap, HashSet};

use axle_hir_core::ids::TypeId;

use axle_hir::program::{HirProgram, HirTypeDef};

use axle_sema_kernel::dataflow;

/// Derive both inheritance stamps. Idempotent: each stamp is overwritten
/// wholesale, so a rerun over an unchanged table reproduces it exactly.
pub(crate) fn run(program: &mut HirProgram) {
    let children = inverse_base_edges(program);
    let catch = catch_closures(program, &children);
    program.subclass_closure = catch;
    stamp_class_descendants(program, &children);
}

/// Inverse `base` edges over both circuits: `children[b]` lists the types whose
/// **direct** base is `b`.
///
/// Built once so each parent's transitive descendants come from one worklist
/// reachability instead of re-walking every candidate's base chain per
/// (candidate, parent) pair.
fn inverse_base_edges(program: &HirProgram) -> HashMap<u32, Vec<u32>> {
    let mut children: HashMap<u32, Vec<u32>> = HashMap::new();
    for (id, def) in program.types.iter() {
        let base = match def {
            HirTypeDef::Class { base, .. } | HirTypeDef::Exception { base, .. } => *base,
            HirTypeDef::Struct { .. }
            | HirTypeDef::Trait { .. }
            | HirTypeDef::Enum { .. }
            | HirTypeDef::Alias { .. } => None,
        };
        if let Some(b) = base {
            children.entry(b.0).or_default().push(id.0);
        }
    }
    children
}

/// The strict, sorted descendant list of `parent` restricted to the ids in
/// `circuit`.
///
/// `circuit` is the whole answer to "which hierarchy is this": the reachability
/// spans both variants because the index does, and intersecting it with one
/// circuit's members is what keeps a class out of an exception's catch set and
/// an exception out of a class's `is` set — whichever way a malformed `base`
/// edge were to point.
///
/// Paid per parent in the size of what it reaches, not in the size of the
/// circuit: a leaf costs its own lookup, where a scan of the circuit would cost
/// every class in the program.
fn descendants_within(
    parent: TypeId,
    children: &HashMap<u32, Vec<u32>>,
    circuit: &HashSet<u32>,
) -> Vec<TypeId> {
    // The kernel worklist rather than a `base`-chain walk: it enqueues each id
    // at most once, so a hierarchy that somehow closed into a cycle terminates
    // here instead of needing a depth bound to stop it.
    let reachable = dataflow::propagate([parent.0], |n| {
        children.get(&n).into_iter().flatten().copied()
    });
    let mut out: Vec<TypeId> = reachable
        .into_iter()
        .filter(|id| *id != parent.0 && circuit.contains(id))
        .map(TypeId::new)
        .collect();
    out.sort_unstable();
    out
}

/// The inclusive per-exception closure a `catch e : Expected` arm matches.
fn catch_closures(
    program: &HirProgram,
    children: &HashMap<u32, Vec<u32>>,
) -> HashMap<TypeId, Vec<TypeId>> {
    let exceptions = ids_of(program, |def| matches!(def, HirTypeDef::Exception { .. }));
    exceptions
        .iter()
        .map(|parent| {
            let mut ids = vec![TypeId::new(*parent)];
            ids.extend(descendants_within(
                TypeId::new(*parent),
                children,
                &exceptions,
            ));
            (TypeId::new(*parent), ids)
        })
        .collect()
}

/// Carry the strict descendant list onto each class definition.
///
/// Written for every facts-carrying class, including the leaves whose list is
/// empty: the stamp is the whole answer, so leaving a leaf untouched would make
/// "nothing derives from this" and "this pass has not reached it" the same
/// state, which is the ambiguity the field exists to remove.
fn stamp_class_descendants(program: &mut HirProgram, children: &HashMap<u32, Vec<u32>>) {
    let classes = ids_of(program, |def| matches!(def, HirTypeDef::Class { .. }));
    let closures: Vec<(TypeId, Vec<TypeId>)> = classes
        .iter()
        .map(|parent| {
            let parent = TypeId::new(*parent);
            (parent, descendants_within(parent, children, &classes))
        })
        .collect();
    for (parent, descendants) in closures {
        if let Some(facts) = program.type_def_mut(parent).class_facts_mut() {
            facts.descendants = descendants;
        }
    }
}

/// The ids of every type definition `keep` accepts.
fn ids_of(program: &HirProgram, keep: impl Fn(&HirTypeDef) -> bool) -> HashSet<u32> {
    program
        .types
        .iter()
        .filter_map(|(id, def)| keep(def).then_some(id.0))
        .collect()
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::TypeId;

    use axle_hir::program::{HirProgram, HirTypeDef};

    use super::*;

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

    fn class(name: &str, base: Option<TypeId>) -> HirTypeDef {
        HirTypeDef::Class {
            name: name.into(),
            base,
            traits: Vec::new(),
            fields: Vec::new(),
            methods: Vec::new(),
            type_params: Vec::new(),
            type_args: Vec::new(),
            template_id: None,
            span: Span::dummy(),
            facts: Default::default(),
        }
    }

    fn descendants_of(program: &HirProgram, id: TypeId) -> Vec<TypeId> {
        program
            .type_def(id)
            .class_facts()
            .map(|f| f.descendants.clone())
            .expect("a class definition carries its facts")
    }

    #[test]
    fn test_subclass_closure_flat_exception_lists_itself() {
        let mut p = HirProgram::new();
        let a = p.push_type(exc("A", None));
        run(&mut p);
        assert_eq!(p.subclass_closure[&a], vec![a]);
    }

    #[test]
    fn test_subclass_closure_subclass_in_declaration_order() {
        let mut p = HirProgram::new();
        let a = p.push_type(exc("A", None));
        let b = p.push_type(exc("B", Some(a)));
        let c = p.push_type(exc("C", Some(a)));
        run(&mut p);
        assert_eq!(p.subclass_closure[&a], vec![a, b, c]);
        assert_eq!(p.subclass_closure[&b], vec![b]);
    }

    #[test]
    fn test_subclass_closure_transitive_chain_collected() {
        let mut p = HirProgram::new();
        let a = p.push_type(exc("A", None));
        let b = p.push_type(exc("B", Some(a)));
        let c = p.push_type(exc("C", Some(b)));
        run(&mut p);
        assert_eq!(p.subclass_closure[&a], vec![a, b, c]);
        assert_eq!(p.subclass_closure[&b], vec![b, c]);
        assert_eq!(p.subclass_closure[&c], vec![c]);
    }

    /// The class stamp is **strict** — the target is not in its own list, and
    /// the reader adds it. A leaf's empty list therefore means "accepts only
    /// itself", not "accepts nothing".
    #[test]
    fn test_subclass_closure_class_descendants_are_strict_and_transitive() {
        let mut p = HirProgram::new();
        let a = p.push_type(class("A", None));
        let b = p.push_type(class("B", Some(a)));
        let c = p.push_type(class("C", Some(b)));
        run(&mut p);
        assert_eq!(descendants_of(&p, a), vec![b, c]);
        assert_eq!(descendants_of(&p, b), vec![c]);
        assert!(descendants_of(&p, c).is_empty());
    }

    /// A sibling branch is in the common ancestor's set and in neither
    /// sibling's.
    ///
    /// The shape that separates an index walked *down* from each parent from
    /// one walked *up* from each candidate: both answer `{Mid, Leaf}` for a
    /// straight chain, and only the first gets `Other` out of `Mid`'s list.
    /// Codegen adds the target itself back, so a wrong entry here is an `is`
    /// check that accepts an unrelated instance and reads it at the target's
    /// layout.
    #[test]
    fn test_subclass_closure_a_sibling_is_in_the_ancestor_s_set_and_no_other() {
        let mut p = HirProgram::new();
        let root = p.push_type(class("Root", None));
        let mid = p.push_type(class("Mid", Some(root)));
        let leaf = p.push_type(class("Leaf", Some(mid)));
        let other = p.push_type(class("Other", Some(root)));
        run(&mut p);
        assert_eq!(descendants_of(&p, root), vec![mid, leaf, other]);
        assert_eq!(descendants_of(&p, mid), vec![leaf]);
        assert!(descendants_of(&p, leaf).is_empty());
        assert!(descendants_of(&p, other).is_empty());
    }

    /// Descendants are listed in ascending id order — the order the emitted
    /// chain is built in — whatever order the worklist reached them in. Wide
    /// and deep at once, so an unsorted answer cannot match by chance.
    #[test]
    fn test_subclass_closure_descendants_are_sorted_by_id() {
        let mut p = HirProgram::new();
        let root = p.push_type(class("Root", None));
        let mut expected = Vec::new();
        let mut base = root;
        for depth in 0..6 {
            let chained = p.push_type(class(&format!("Chain{depth}"), Some(base)));
            let sibling = p.push_type(class(&format!("Sibling{depth}"), Some(root)));
            expected.extend([chained, sibling]);
            base = chained;
        }
        run(&mut p);
        assert_eq!(descendants_of(&p, root), expected);
    }

    /// A class minted after the pass answers the empty list, which codegen
    /// reads as "accepts only this class". The direction is the whole point: a
    /// missing entry must reject a subclass that should have matched, never
    /// admit one that should not.
    #[test]
    fn test_subclass_closure_a_class_minted_after_the_pass_defaults_to_no_descendants() {
        let mut p = HirProgram::new();
        let root = p.push_type(class("Root", None));
        let derived = p.push_type(class("Derived", Some(root)));
        run(&mut p);
        // Minted after the closure was stamped, exactly as `trait_box_synth`
        // does: nothing derives from it, so the empty default is its answer.
        let late = p.push_type(class("Late", None));
        assert!(descendants_of(&p, late).is_empty());
        // And the pass did not have to be re-run for the earlier answer to hold.
        assert_eq!(descendants_of(&p, root), vec![derived]);
    }

    /// The two circuits do not leak into each other: an exception never appears
    /// in a class's `is` set, and a class never in an exception's catch set.
    #[test]
    fn test_subclass_closure_keeps_the_two_circuits_apart() {
        let mut p = HirProgram::new();
        let root_class = p.push_type(class("Shape", None));
        let sub_class = p.push_type(class("Circle", Some(root_class)));
        let root_exc = p.push_type(exc("Failure", None));
        let sub_exc = p.push_type(exc("IoFailure", Some(root_exc)));
        run(&mut p);
        assert_eq!(descendants_of(&p, root_class), vec![sub_class]);
        assert_eq!(p.subclass_closure[&root_exc], vec![root_exc, sub_exc]);
        assert!(!p.subclass_closure.contains_key(&root_class));
    }

    /// A rerun reproduces both stamps rather than accumulating into them.
    #[test]
    fn test_subclass_closure_rerun_is_idempotent() {
        let mut p = HirProgram::new();
        let a = p.push_type(class("A", None));
        let b = p.push_type(class("B", Some(a)));
        let e = p.push_type(exc("E", None));
        run(&mut p);
        run(&mut p);
        assert_eq!(descendants_of(&p, a), vec![b]);
        assert_eq!(p.subclass_closure[&e], vec![e]);
    }
}
