//! Which types a synthesis run leaves with a destructor, and the ancestor each
//! one chains to.
//!
//! A type gets a destructor for one of four reasons, each closing over the one
//! before it:
//!
//! | # | Reason | How it is found |
//! |---|---|---|
//! | 1 | it declares one | the explicit set |
//! | 2 | one of its own fields owns heap storage | the field's type (an enum field whose payload owns a resource included), or an owned `string` field |
//! | 3 | one of its fields holds a **value** whose type is in the set | closed to a fixpoint over the field graph |
//! | 4 | an ancestor is in the set | closed over the subclass edges: a chain-only destructor |
//!
//! A struct joins on the same terms as a class, with no base: it is a value,
//! but a field of it can hold an allocation, and going out of scope is the only
//! moment that becomes unreachable. Left out, its fields are an undecided leak.
//!
//! Reason 3 is separate from [`is_owned_heap_field`], which answers from the
//! type alone: this answer depends on the set being built, so it is built here
//! rather than asked circularly there.
//!
//! Element classification reads the **full** set: an `Inner[]` field needs
//! `DtorThenFree(Inner)` before `Inner`'s destructor is on the program.
//!
//! Entry: the program before any destructor is synthesised. Exit: the set, the
//! base edges, and each type's nearest ancestor in the set.

use std::collections::{HashMap, HashSet};

use axle_common::limits;
use axle_hir_core::ids::TypeId;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::FieldSlot;

use axle_hir::program::{HirField, HirProgram, HirTypeDef};

use axle_hir_core::ty::hierarchy::walk_chain;
use axle_sema_kernel::dataflow;

use super::field_cleanup::is_owned_heap_field;

/// The types a run leaves with a destructor.
pub(super) struct TeardownSet {
    /// The types that already declare a destructor. None may gain a second one:
    /// the registry asserts one destructor per class.
    explicit: HashSet<TypeId>,
    /// Every type with a destructor once the run is done.
    all: HashSet<TypeId>,
    /// Each type's base, for the types that can carry fields.
    bases: HashMap<TypeId, Option<TypeId>>,
    /// Each type's flattened field count.
    field_counts: HashMap<TypeId, usize>,
}

impl TeardownSet {
    /// The set for `program`, given the `string` fields that own their buffer.
    pub(super) fn of(program: &HirProgram, owned_strings: &HashSet<FieldSlot>) -> Self {
        let explicit: HashSet<TypeId> = program
            .functions
            .iter()
            .filter_map(|f| f.kind.destructor_class())
            .collect();
        let mut bases = HashMap::new();
        let mut field_counts = HashMap::new();
        let mut owners = HashSet::new();
        for (tid, def) in &program.types {
            let Some((base, fields)) = layout_of(def) else {
                continue;
            };
            bases.insert(*tid, base);
            field_counts.insert(*tid, fields.len());
            let owns_a_field = fields.iter().enumerate().any(|(index, field)| {
                let slot = FieldSlot {
                    origin: *tid,
                    index: index as u32,
                };
                is_owned_heap_field(&field.ty)
                    || owned_strings.contains(&slot)
                    || program.holds_owning_enum(&field.ty)
            });
            if owns_a_field {
                owners.insert(*tid);
            }
        }
        let owners = closed_over(owners, &containers_by_held_value(program));
        let seeds: HashSet<TypeId> = explicit.union(&owners).copied().collect();
        let all = closed_over(seeds, &subclasses_by_base(&bases));
        TeardownSet {
            explicit,
            all,
            bases,
            field_counts,
        }
    }

    pub(super) fn explicit(&self) -> &HashSet<TypeId> {
        &self.explicit
    }

    pub(super) fn all(&self) -> &HashSet<TypeId> {
        &self.all
    }

    /// The index of `tid`'s first own field: the fields before it are its
    /// base's, released by the base's destructor.
    pub(super) fn own_fields_from(&self, tid: TypeId) -> usize {
        self.bases
            .get(&tid)
            .copied()
            .flatten()
            .and_then(|base| self.field_counts.get(&base).copied())
            .unwrap_or(0)
    }

    /// The chain target of `tid`'s destructor: its nearest ancestor in the set.
    ///
    /// The kernel walk's two cuts lose no ancestor: a cycle closes only once
    /// its whole membership is visited, and a chain past the depth cap is read
    /// downstream as a too-deep prefix.
    pub(super) fn nearest_base_with_destructor(&self, tid: TypeId) -> Option<TypeId> {
        walk_chain(tid, limits::MAX_INHERITANCE_DEPTH as u32, |t| {
            self.bases.get(&t).copied().flatten()
        })
        .beyond_start()
        .iter()
        .copied()
        .find(|base| self.all.contains(base))
    }
}

/// The base and the fields of a type that can carry fields.
fn layout_of(def: &HirTypeDef) -> Option<(Option<TypeId>, &[HirField])> {
    match def {
        HirTypeDef::Class { base, fields, .. } | HirTypeDef::Exception { base, fields, .. } => {
            Some((*base, fields))
        }
        HirTypeDef::Struct { fields, .. } => Some((None, fields)),
        HirTypeDef::Trait { .. } | HirTypeDef::Enum { .. } | HirTypeDef::Alias { .. } => None,
    }
}

/// `seeds` and everything reachable from them along `successors`, through the
/// kernel worklist: each type is enqueued once whatever the graph does.
fn closed_over(
    seeds: HashSet<TypeId>,
    successors: &HashMap<TypeId, Vec<TypeId>>,
) -> HashSet<TypeId> {
    dataflow::propagate(seeds.iter().map(|tid| tid.0), |node| {
        successors
            .get(&TypeId::new(node))
            .into_iter()
            .flatten()
            .map(|tid| tid.0)
    })
    .into_iter()
    .map(TypeId::new)
    .collect()
}

/// Held type → the types holding a value of it in a field: the inverted field
/// graph, so a nested owner reaches its container.
fn containers_by_held_value(program: &HirProgram) -> HashMap<TypeId, Vec<TypeId>> {
    let mut containers: HashMap<TypeId, Vec<TypeId>> = HashMap::new();
    for (tid, def) in &program.types {
        let Some((_, fields)) = layout_of(def) else {
            continue;
        };
        for field in fields {
            if let HirType::User(held) = &field.ty {
                containers.entry(*held).or_default().push(*tid);
            }
        }
    }
    containers
}

/// Base → its direct subclasses.
fn subclasses_by_base(bases: &HashMap<TypeId, Option<TypeId>>) -> HashMap<TypeId, Vec<TypeId>> {
    let mut subclasses: HashMap<TypeId, Vec<TypeId>> = HashMap::new();
    for (tid, base) in bases {
        if let Some(base) = base {
            subclasses.entry(*base).or_default().push(*tid);
        }
    }
    subclasses
}

#[cfg(test)]
#[path = "teardown_set_tests.rs"]
mod tests;
