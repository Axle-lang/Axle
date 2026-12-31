//! Which types a synthesis run leaves with a destructor, and the ancestor each
//! one chains to.
//!
//! A type gets a destructor for one of five reasons, each closing over the ones
//! before it:
//!
//! | # | Reason | How it is found |
//! |---|---|---|
//! | 1 | it declares one | the explicit set |
//! | 2 | one of its own fields owns heap storage | the field's type (an enum field whose payload owns a resource included), or an owned `string` field |
//! | 3 | one of its fields holds a **value** whose type is in the set | closed to a fixpoint over the field graph |
//! | 4 | an ancestor is in the set | closed over the subclass edges: a chain-only destructor |
//! | 5 | a subclass has a release of its own | the ancestors of reasons 1 to 3: an owner typed by the base may hold the subclass |
//!
//! Reason 5 pulls in no sibling: a class beside the one that owns has nothing to
//! release, and its base's destructor is empty.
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
//! base edges, and each type's nearest ancestor whose destructor does something.

use std::collections::{HashMap, HashSet};

use axle_common::limits;
use axle_hir_core::ids::TypeId;
use axle_hir_core::positions::FieldIndex;
use axle_hir_core::ty::hierarchy::walk_chain;
use axle_hir_core::ty::{ArraySize, HirType};
use axle_hir_core::verdict::FieldSlot;

use axle_hir::program::{HirField, HirProgram, HirTypeDef};

use axle_sema_kernel::dataflow;

use super::field_cleanup::is_owned_heap_field;
use super::field_teardown::FieldTeardowns;
use crate::hir_passes::memory::slot_tables::SlotTables;

/// The types a run leaves with a destructor.
pub(super) struct TeardownSet {
    /// The types that already declare a destructor. None may gain a second one:
    /// the registry asserts one destructor per class.
    explicit: HashSet<TypeId>,
    /// The types whose own teardown does something: they declare a destructor or
    /// one of their own fields owns storage.
    own_release: HashSet<TypeId>,
    /// The types whose destructor does something, itself or through a base's.
    /// The others of `all` have an empty one.
    releasing: HashSet<TypeId>,
    /// Every type with a destructor once the run is done.
    all: HashSet<TypeId>,
    /// The types that name a trait: a slot typed by one is released by the object it holds.
    traits: HashSet<TypeId>,
    layouts: Layouts,
}

/// The inheritance and the flattened layout of the types that can carry fields.
struct Layouts {
    bases: HashMap<TypeId, Option<TypeId>>,
    /// Each type's field count, its bases' fields included.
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
        for (tid, def) in &program.types {
            if let Some((base, fields)) = layout_of(def) {
                bases.insert(*tid, base);
                field_counts.insert(*tid, fields.len());
            }
        }
        let layouts = Layouts {
            bases,
            field_counts,
        };
        let traits = program.trait_ids();
        let mut owners = HashSet::new();
        for (tid, def) in &program.types {
            let owns_a_field = layouts.own_fields(*tid, def).any(|(index, field)| {
                let slot = FieldSlot {
                    origin: *tid,
                    index,
                };
                is_owned_heap_field(&field.ty, &traits)
                    || owned_strings.contains(&slot)
                    || program.holds_owning_enum(&field.ty)
            });
            if owns_a_field {
                owners.insert(*tid);
            }
        }
        let owners = closed_over(owners, &layouts.containers_by_held_value(program));
        let own_release: HashSet<TypeId> = explicit.union(&owners).copied().collect();
        let releasing = closed_over(own_release.clone(), &layouts.subclasses_by_base());
        let mut all = releasing.clone();
        for class in &own_release {
            all.extend(Self::bases_owning_a(program, *class));
        }
        TeardownSet {
            explicit,
            own_release,
            releasing,
            all,
            traits,
            layouts,
        }
    }

    /// The ancestors of `class`, nearest first, that an owner of a `class` may
    /// be typed by.
    ///
    /// An `exception` is released by the runtime under its thrown class, and a
    /// class of the standard library was laid out without this program's
    /// subclasses in view: neither can be asked what it holds. A generic class
    /// still waiting for its arguments has no instance.
    pub(super) fn bases_owning_a(program: &HirProgram, class: TypeId) -> Vec<TypeId> {
        if program.is_open_generic(class) {
            return Vec::new();
        }
        program
            .base_chain(class)
            .skip(1)
            .filter(|base| {
                program
                    .type_def(*base)
                    .class_facts()
                    .is_some_and(|facts| facts.origin.layout_is_mutable_here())
            })
            .collect()
    }

    /// The types whose own teardown does something, whatever their bases do.
    pub(super) fn classes_with_their_own_release(&self) -> impl Iterator<Item = TypeId> + '_ {
        self.own_release.iter().copied()
    }

    pub(super) fn explicit(&self) -> &HashSet<TypeId> {
        &self.explicit
    }

    pub(super) fn all(&self) -> &HashSet<TypeId> {
        &self.all
    }

    /// How each field of `program` is released once these types have their destructor.
    pub(super) fn fields_of<'a>(&'a self, program: &'a HirProgram) -> FieldTeardowns<'a> {
        FieldTeardowns {
            program,
            slots: SlotTables {
                destructors: &self.all,
                traits: &self.traits,
                types: &program.types,
                handle_classes: &program.stdlib_handle_classes,
            },
        }
    }

    /// The index of `tid`'s first own field: the fields before it are its
    /// base's, released by the base's destructor.
    pub(super) fn own_fields_from(&self, tid: TypeId) -> usize {
        self.layouts.own_fields_from(tid)
    }

    /// The chain target of `tid`'s destructor: its nearest ancestor whose
    /// destructor does something. An empty one is not worth a call.
    ///
    /// The kernel walk's two cuts lose no ancestor: a cycle closes only once
    /// its whole membership is visited, and a chain past the depth cap is read
    /// downstream as a too-deep prefix.
    pub(super) fn nearest_base_with_destructor(&self, tid: TypeId) -> Option<TypeId> {
        walk_chain(tid, limits::MAX_INHERITANCE_DEPTH as u32, |t| {
            self.layouts.base_of(t)
        })
        .beyond_start()
        .iter()
        .copied()
        .find(|base| self.releasing.contains(base))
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

/// The type of the values a field of type `ty` lays out inside its holder: its own, or
/// that of its slots for a `T[N]`.
fn laid_out_inside(ty: &HirType) -> &HirType {
    let mut inner = ty;
    while let HirType::Array {
        size: ArraySize::Static(_),
        elem,
    } = inner
    {
        inner = elem;
    }
    inner
}

/// `seeds` and everything reachable from them along `successors`, through the
/// kernel worklist: each type is enqueued once whatever the graph does.
fn closed_over(
    seeds: HashSet<TypeId>,
    successors: &HashMap<TypeId, Vec<TypeId>>,
) -> HashSet<TypeId> {
    dataflow::propagate(seeds, |ty| {
        successors.get(&ty).into_iter().flatten().copied()
    })
}

impl Layouts {
    fn base_of(&self, tid: TypeId) -> Option<TypeId> {
        self.bases.get(&tid).copied().flatten()
    }

    /// The index of `tid`'s first own field.
    fn own_fields_from(&self, tid: TypeId) -> usize {
        self.base_of(tid)
            .and_then(|base| self.field_counts.get(&base).copied())
            .unwrap_or(0)
    }

    /// The fields `tid` declares itself, each with its index in the layout.
    fn own_fields<'def>(
        &self,
        tid: TypeId,
        def: &'def HirTypeDef,
    ) -> impl Iterator<Item = (FieldIndex, &'def HirField)> {
        let fields = layout_of(def).map_or(&[][..], |(_, fields)| fields);
        FieldIndex::numbered(fields).skip(self.own_fields_from(tid))
    }

    /// Held type → the types holding a value of it in a field of their own, alone or in
    /// the slots of a `T[N]`: the inverted field graph, so a nested owner reaches its
    /// container.
    fn containers_by_held_value(&self, program: &HirProgram) -> HashMap<TypeId, Vec<TypeId>> {
        let mut containers: HashMap<TypeId, Vec<TypeId>> = HashMap::new();
        for (tid, def) in &program.types {
            for (_, field) in self.own_fields(*tid, def) {
                if let HirType::User(held) = laid_out_inside(&field.ty) {
                    containers.entry(*held).or_default().push(*tid);
                }
            }
        }
        containers
    }

    /// Base → its direct subclasses.
    fn subclasses_by_base(&self) -> HashMap<TypeId, Vec<TypeId>> {
        let mut subclasses: HashMap<TypeId, Vec<TypeId>> = HashMap::new();
        for (tid, base) in &self.bases {
            if let Some(base) = base {
                subclasses.entry(*base).or_default().push(*tid);
            }
        }
        subclasses
    }
}

#[cfg(test)]
#[path = "teardown_set_tests.rs"]
mod tests;
