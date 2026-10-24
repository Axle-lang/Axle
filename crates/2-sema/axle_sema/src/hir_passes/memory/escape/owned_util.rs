//! Shared owned-graph classifiers for the escape passes.
//!
//! These answer the two questions both the owned-child stack promotion
//! ([`super::owned_stack`]) and the arena pass ([`super::arena`]) ask about
//! a class's owned heap fields and about which classes carry a destructor.
//! Kept apart from either pass so the two read the same facts and cannot
//! drift.

use std::collections::{HashMap, HashSet};

use axle_hir::{Finalization, HirProgram, HirType, HirTypeDef, TypeId};

/// A `HeapOwned<class>` field's class id (`None` for a POD / buffer /
/// shared / borrow field). Mirrors `arena::frame_escape::classify::is_heap_owned_object`.
pub(super) fn owned_heap_field_class(ty: &HirType) -> Option<TypeId> {
    match ty {
        HirType::HeapOwned(inner) => inner.peel_class_id(),
        _ => None,
    }
}

/// Owned-heap field indices of a class / exception type-def, in layout
/// order. Empty for a non-aggregate.
pub(super) fn owned_heap_field_indices(types: &[(TypeId, HirTypeDef)], class: TypeId) -> Vec<u32> {
    let Some((_, def)) = types.get(class.0 as usize) else {
        return Vec::new();
    };
    let fields = match def {
        HirTypeDef::Class { fields, .. } | HirTypeDef::Exception { fields, .. } => fields,
        HirTypeDef::Struct { .. }
        | HirTypeDef::Trait { .. }
        | HirTypeDef::Enum { .. }
        | HirTypeDef::Alias { .. } => return Vec::new(),
    };
    fields
        .iter()
        .enumerate()
        .filter(|(_, f)| owned_heap_field_class(&f.ty).is_some())
        .map(|(i, _)| i as u32)
        .collect()
}

/// Set of class `TypeId`s declaring a destructor — the shared
/// [`HirProgram::destructor_classes`] derivation. A class in it is a
/// **non-leaf** owned graph: it must never be arena-promoted (the reset
/// skips per-object dtors) and never counts as a stack-promotable leaf
/// child (its own owned children would need their dtor to run).
pub(super) fn collect_destructor_classes(program: &HirProgram) -> HashSet<TypeId> {
    program.destructor_classes()
}

/// What tearing each class down *does*, for the tier decisions that ask.
///
/// # Why a map and not [`collect_destructor_classes`]
///
/// The set answers one bit — "is there a destructor" — and a tier decision
/// needs three answers, because two of them are not the same refusal. A
/// user-written `drop()` may close a handle, so a bulk reclaim must not take
/// its storage. A **synthesised** field-release destructor runs no user code:
/// what it owes is the deallocation of what its fields point at, which is a
/// question about *those fields' tiers*, not about this class.
///
/// # What an absent entry means
///
/// [`Finalization::UserEffecting`], the same direction
/// [`ClassFacts`](axle_hir::ClassFacts) takes for every fact it carries. A type
/// with no facts slot — an `exception` is a distinct circuit and has none —
/// therefore forfeits the cheap tier rather than having an effect skipped when
/// its chunk is recycled. Built once per pass, like the set it sits beside, so
/// the per-allocation lookup stays O(1).
///
/// # Why the destructor id rides along
///
/// A caller that promotes a non-trivial class needs the function to register,
/// and that is [`DtorOrigin::function`] — carried on the very [`ClassFacts`]
/// this walk already opens. Collecting the two together is one pass over
/// `program.types`; asking for the id separately means a second scan, over
/// `program.functions`, rebuilding an index the class already holds.
pub(super) fn collect_teardown(program: &HirProgram) -> HashMap<TypeId, ClassTeardown> {
    program
        .types
        .iter()
        .filter_map(|(tid, def)| {
            let facts = def.class_facts()?;
            Some((
                *tid,
                ClassTeardown {
                    finalization: facts.finalization,
                    dtor: facts.dtor.function(),
                },
            ))
        })
        .collect()
}

/// What one class's teardown is, and which function performs it.
#[derive(Clone, Copy)]
pub(super) struct ClassTeardown {
    /// What running the teardown does — see [`Finalization`].
    pub finalization: Finalization,
    /// The destructor to invoke, or hand to an allocator that will. `None`
    /// exactly when [`Self::finalization`] is [`Finalization::Trivial`], since
    /// both are derived from the same [`DtorOrigin`] by one pass.
    pub dtor: Option<axle_hir::FunctionId>,
}

/// The verdict for `class`, conservative when nothing recorded one.
pub(super) fn finalization_of(map: &HashMap<TypeId, ClassTeardown>, class: TypeId) -> Finalization {
    map.get(&class)
        .map(|t| t.finalization)
        .unwrap_or(Finalization::UserEffecting)
}
