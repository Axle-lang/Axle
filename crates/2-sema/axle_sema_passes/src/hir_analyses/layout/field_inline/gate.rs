//! Which `(class, field)` pairs are *shaped* like an inlinable child.
//!
//! Entry: the final type table. Exit: the candidate map [`super::run`] hands to
//! [`super::scan`], plus the cycle filter applied to the survivors.
//!
//! Shape only. Whether the program ever observes a field apart from its parent
//! is a question about bodies, and it lives next door. Splitting the two is
//! what lets the exclusion list — stdlib, throwable, machine frame, polymorphic,
//! destructor-bearing — be read as one list rather than found among a walk.

use std::collections::{HashMap, HashSet};

use axle_hir_core::ids::TypeId;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::{FieldSlot, RttiLayout};

use axle_hir::program::{HirProgram, HirTypeDef};

use axle_sema_kernel::dataflow;

/// Every `(class, field)` whose *shape* admits inlining, mapped to the child
/// class it would inline. Shape only — whether the program observes the field
/// apart from its parent is the scan's question.
pub(super) fn candidates(program: &HirProgram) -> HashMap<FieldSlot, TypeId> {
    let with_destructor = program.destructor_classes();
    // Collected once, not re-scanned per type: `functions` is the largest
    // table in the program and the answer does not depend on which type is
    // being asked about.
    let frames: HashSet<TypeId> = program
        .functions
        .iter()
        .filter_map(|f| f.machine_frame())
        .collect();
    let hierarchical = hierarchical_classes(program);
    let mut out = HashMap::new();
    for (id, def) in &program.types {
        if !host_admits(program, *id, def, &frames, &hierarchical) {
            continue;
        }
        let HirTypeDef::Class { fields, .. } = def else {
            continue;
        };
        for (index, field) in fields.iter().enumerate() {
            if let Some(child) = owned_class(&field.ty) {
                if child_admits(program, child, &with_destructor, &frames, &hierarchical) {
                    out.insert(
                        FieldSlot {
                            origin: *id,
                            index: index as u32,
                        },
                        child,
                    );
                }
            }
        }
    }
    out
}

/// Every class that shares a layout with another: it has a base, or something
/// has it as one.
///
/// Inheritance is flattened, so a derived class re-lists its base's fields in
/// its **own** layout while every access to one still names the base as the
/// field's `origin`. A decision keyed on the declaring class therefore reaches
/// two layouts and is applied to one — the derived class emits the pointer the
/// declaration spells, the access addresses the sub-object the base was given,
/// and the read lands on the first bytes of the wrong object. No crash, no
/// diagnostic.
///
/// A subclass is disqualifying in the other direction too: `f : Wrap` may hold
/// a `new Wrap2()`, and folding *that* into the parent writes a derived
/// object's bytes into a slot sized for its base.
///
/// Both directions are answered by one set, because the property that matters —
/// "is this class's layout the only one carrying these fields" — is symmetric.
fn hierarchical_classes(program: &HirProgram) -> HashSet<TypeId> {
    let mut out = HashSet::new();
    for (id, def) in &program.types {
        if let HirTypeDef::Class { base: Some(b), .. } = def {
            out.insert(*id);
            out.insert(*b);
        }
    }
    out
}

/// Whether a class may hold an inlined child: a user class, not throwable, not
/// stdlib, not a machine frame, and not part of a class hierarchy.
fn host_admits(
    program: &HirProgram,
    id: TypeId,
    def: &HirTypeDef,
    frames: &HashSet<TypeId>,
    hierarchical: &HashSet<TypeId>,
) -> bool {
    matches!(def, HirTypeDef::Class { .. })
        && !program.class_is_throwable(id)
        && !program.stdlib_classes.contains(&id)
        // A promised parent is one whose own offsets the other side walks, and
        // folding a sub-object into it moves every field after it.
        //
        // No well-formed program reaches this arm: `hir_checks::extern_layout` refuses a
        // class-typed field on a promised record (E0749) before layout runs. The guard
        // stays because the thing in front of it is a *diagnostic*, one reorder away from
        // not running; this costs a set lookup, the alternative a moved record on the other side.
        && !program.layout_repr.contains_key(&id)
        && !frames.contains(&id)
        && !hierarchical.contains(&id)
}

/// Whether a class may *be* inlined: everything [`host_admits`] requires, plus
/// monomorphism — a child whose RTTI tag can be read may be addressed as a base
/// whose layout its parent does not have.
fn child_admits(
    program: &HirProgram,
    id: TypeId,
    with_destructor: &HashSet<TypeId>,
    frames: &HashSet<TypeId>,
    hierarchical: &HashSet<TypeId>,
) -> bool {
    tag_is_never_read(program, id)
        && !program.class_is_throwable(id)
        && !program.stdlib_classes.contains(&id)
        && !program.stdlib_handle_classes.contains(&id)
        // An `extern "C"` child keeps its declared layout, and folding it into
        // a parent changes what the *parent* looks like, not the child — but a
        // parent holding a C struct by value is a parent whose own offsets the
        // other side may be walking. Refused on both sides for one reason.
        && !program.layout_repr.contains_key(&id)
        && !frames.contains(&id)
        // A class in a hierarchy shares its fields with another layout — see
        // `hierarchical_classes`. The monomorphism clause is a different question: it
        // says the tag is never *read*, which a concretely-used base can satisfy while still having one.
        && !hierarchical.contains(&id)
        // A destructor makes an overwrite a skipped teardown. Without one the
        // child holds nothing to release, so constructing over it is a field
        // overwrite and nothing else.
        && !with_destructor.contains(&id)
}

/// Whether nothing in the program can read `id`'s runtime tag — the
/// monomorphism half of [`child_admits`].
///
/// Read off [`RttiLayout`], stamped on the class definition by
/// `hir_analyses::rtti_layout`, which is the reading codegen's layout takes as
/// well — one fact, one spelling, because two readings of a class's layout are
/// one refactor away from disagreeing silently, both answers being plausible.
///
/// A type carrying no class facts, or a slot still reserved, answers `false`:
/// the conservative direction here declines an inlining rather than granting
/// one against a layout nobody has decided yet.
fn tag_is_never_read(program: &HirProgram, id: TypeId) -> bool {
    matches!(
        program
            .resolved_def(id)
            .and_then(|def| def.class_facts())
            .map(|facts| facts.rtti),
        Some(RttiLayout::Tagless)
    )
}

/// The class behind an owned class-typed field, or `None` for anything else —
/// a primitive, an array, and every refcounted handle (`Shared` / `Weak`),
/// which are shared by construction and so never inlinable.
fn owned_class(ty: &HirType) -> Option<TypeId> {
    match ty {
        HirType::HeapOwned(inner) => match inner.as_ref() {
            HirType::User(id) => Some(*id),
            _ => None,
        },
        _ => None,
    }
}

/// Drop any field whose inlining would make a type contain itself.
///
/// `chosen` is walked to a fixpoint rather than filtered once: dropping an edge
/// can break a cycle that made another edge look cyclic, and keeping an edge
/// that is only *part* of a cycle is exactly as unbounded as keeping all of it.
pub(super) fn drop_cycles(chosen: &mut Vec<FieldSlot>, candidates: &HashMap<FieldSlot, TypeId>) {
    loop {
        // Keyed on the bare id the kernel's worklist speaks: it holds no type
        // table, so the caller owns the universe and hands it plain ids (R-09).
        let edges: HashMap<u32, Vec<u32>> = chosen.iter().fold(HashMap::new(), |mut acc, f| {
            if let Some(child) = candidates.get(f) {
                acc.entry(f.origin.0).or_default().push(child.0);
            }
            acc
        });
        let Some(cyclic) = chosen.iter().copied().find(|f| {
            candidates
                .get(f)
                .is_some_and(|c| reaches(&edges, *c, f.origin))
        }) else {
            return;
        };
        chosen.retain(|f| *f != cyclic);
    }
}

/// Whether `from` reaches `target` through inlined-field edges (inclusive: a
/// class reaches itself, which is the direct `class C { c : C; }` cycle).
///
/// [`dataflow::propagate`] *is* the reachability worklist: it seeds the set
/// with `from`, so the inclusive arm needs no separate test, and it enqueues
/// each class exactly once, so the cyclic edge relation this is asked about
/// drains rather than spins. The kernel owns termination; this module owns what
/// a node and an edge mean.
fn reaches(edges: &HashMap<u32, Vec<u32>>, from: TypeId, target: TypeId) -> bool {
    dataflow::propagate([from.0], |n| edges.get(&n).cloned().unwrap_or_default())
        .contains(&target.0)
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use axle_hir_core::ids::TypeId;

    use super::{drop_cycles, FieldSlot};

    /// `(class, field) -> child` for a hand-built edge list.
    fn graph(edges: &[(u32, u32, u32)]) -> (Vec<FieldSlot>, HashMap<FieldSlot, TypeId>) {
        let chosen: Vec<FieldSlot> = edges
            .iter()
            .map(|(host, index, _)| FieldSlot {
                origin: TypeId::new(*host),
                index: *index,
            })
            .collect();
        let candidates = edges
            .iter()
            .map(|(host, index, child)| {
                (
                    FieldSlot {
                        origin: TypeId::new(*host),
                        index: *index,
                    },
                    TypeId::new(*child),
                )
            })
            .collect();
        (chosen, candidates)
    }

    /// An acyclic chain keeps every edge: nothing here can make a class
    /// contain itself, so nothing is dropped.
    #[test]
    fn test_drop_cycles_acyclic_chain_keeps_every_edge() {
        let (mut chosen, candidates) = graph(&[(1, 0, 2), (2, 0, 3)]);
        drop_cycles(&mut chosen, &candidates);
        assert_eq!(
            chosen,
            vec![
                FieldSlot {
                    origin: TypeId::new(1),
                    index: 0
                },
                FieldSlot {
                    origin: TypeId::new(2),
                    index: 0
                }
            ]
        );
    }

    /// `class C { c : C; }` — the inclusive arm of the reachability test: the
    /// child *is* the host, so the edge is its own cycle and must go.
    #[test]
    fn test_drop_cycles_direct_self_reference_is_dropped() {
        let (mut chosen, candidates) = graph(&[(1, 0, 1)]);
        drop_cycles(&mut chosen, &candidates);
        assert!(chosen.is_empty(), "a self-inlining field must be dropped");
    }

    /// A mutually referring pair loses **one** edge, not both: dropping the
    /// first breaks the cycle, and the second is then a plain acyclic edge
    /// that still buys an allocation. A formulation that drops every edge
    /// whose endpoints lie on a cycle would empty this and silently cost the
    /// surviving inlining.
    #[test]
    fn test_drop_cycles_mutual_pair_keeps_one_edge() {
        let (mut chosen, candidates) = graph(&[(1, 0, 2), (2, 0, 1)]);
        drop_cycles(&mut chosen, &candidates);
        assert_eq!(
            chosen,
            vec![FieldSlot {
                origin: TypeId::new(2),
                index: 0
            }],
            "exactly the first cyclic edge in `chosen` order is removed"
        );
    }

    /// An edge *between* two cycles is on no cycle and survives.
    ///
    /// `1 ↔ 2`, `3 ↔ 4`, plus `2 → 3`: every one of the four classes lies on a
    /// cycle, yet `3` never reaches `2`, so folding `3` into `2` cannot make
    /// anything contain itself. "Both endpoints are on a cycle" is a strictly
    /// coarser question than "this edge is on a cycle", and answering the
    /// coarser one here drops an edge that costs an allocation for nothing.
    #[test]
    fn test_drop_cycles_edge_between_two_disjoint_cycles_survives() {
        let (mut chosen, candidates) =
            graph(&[(1, 0, 2), (2, 0, 1), (3, 0, 4), (4, 0, 3), (2, 1, 3)]);
        drop_cycles(&mut chosen, &candidates);
        assert_eq!(
            chosen,
            vec![
                FieldSlot {
                    origin: TypeId::new(2),
                    index: 0
                },
                FieldSlot {
                    origin: TypeId::new(4),
                    index: 0
                },
                FieldSlot {
                    origin: TypeId::new(2),
                    index: 1
                }
            ],
            "the bridging edge 2 → 3 lies on no cycle and must survive"
        );
    }
}
