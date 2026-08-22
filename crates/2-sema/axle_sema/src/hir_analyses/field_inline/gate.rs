//! Which `(class, field)` pairs are *shaped* like an inlinable child.
//!
//! Entry: the final type table. Exit: the candidate map [`super::run`] hands to
//! [`super::scan`], plus the cycle filter applied to the survivors.
//!
//! Shape only. Whether the program ever observes a field apart from its parent
//! is a question about bodies, and it lives next door. Splitting the two is
//! what lets the exclusion list — stdlib, throwable, async frame, polymorphic,
//! destructor-bearing — be read as one list rather than found among a walk.

use super::FieldRef;
use axle_hir::{HirProgram, HirType, HirTypeDef, TypeId};
use std::collections::{HashMap, HashSet};

/// Every `(class, field)` whose *shape* admits inlining, mapped to the child
/// class it would inline. Shape only — whether the program observes the field
/// apart from its parent is the scan's question.
pub(super) fn candidates(program: &HirProgram) -> HashMap<FieldRef, TypeId> {
    let with_destructor = program.destructor_classes();
    // Collected once, not re-scanned per type: `functions` is the largest
    // table in the program and the answer does not depend on which type is
    // being asked about.
    let frames: HashSet<TypeId> = program
        .functions
        .iter()
        .filter_map(|f| f.async_frame)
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
                    out.insert((*id, index as u32), child);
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
/// stdlib, not an `async fn` frame, and not part of a class hierarchy.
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
        // No well-formed program reaches this arm: a class-typed field is the
        // only thing that folds, and `hir_checks::extern_layout` refuses one on
        // a promised record (E0749) before layout runs. The guard stays because
        // the thing standing in front of it is a *diagnostic*, and a diagnostic
        // is one gate away from not running — a check reordered, a mode that
        // suppresses it. This costs a set lookup; the alternative costs a
        // record whose fields moved under a reader on the other side.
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
    program.tagless_classes.contains(&id)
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
        // `hierarchical_classes`. `tagless_classes` is not the same question:
        // it says the RTTI tag is never *read*, which a base whose subclass is
        // only ever used concretely can satisfy while still having one.
        && !hierarchical.contains(&id)
        // A destructor makes an overwrite a skipped teardown. Without one the
        // child holds nothing to release, so constructing over it is a field
        // overwrite and nothing else.
        && !with_destructor.contains(&id)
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
pub(super) fn drop_cycles(chosen: &mut Vec<FieldRef>, candidates: &HashMap<FieldRef, TypeId>) {
    loop {
        let edges: HashMap<TypeId, Vec<TypeId>> =
            chosen.iter().fold(HashMap::new(), |mut acc, f| {
                if let Some(child) = candidates.get(f) {
                    acc.entry(f.0).or_default().push(*child);
                }
                acc
            });
        let Some(cyclic) = chosen
            .iter()
            .copied()
            .find(|f| candidates.get(f).is_some_and(|c| reaches(&edges, *c, f.0)))
        else {
            return;
        };
        chosen.retain(|f| *f != cyclic);
    }
}

/// Whether `from` reaches `target` through inlined-field edges (inclusive: a
/// class reaches itself, which is the direct `class C { c : C; }` cycle).
fn reaches(edges: &HashMap<TypeId, Vec<TypeId>>, from: TypeId, target: TypeId) -> bool {
    let mut seen = HashSet::new();
    let mut stack = vec![from];
    while let Some(node) = stack.pop() {
        if node == target {
            return true;
        }
        if !seen.insert(node) {
            continue;
        }
        stack.extend(edges.get(&node).into_iter().flatten().copied());
    }
    false
}
