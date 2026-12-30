//! What each name denotes: the object another name denotes too, the field it was
//! read out of, or storage inside something another binding releases.
//!
//! `let b = a;` gives the object `a` names a second name, so `drop a;` leaves
//! `b` reading a freed block, and so does `let b = h.n; drop h;` (the field's
//! storage goes with its owner) and `let b = a.me(); drop a;` (a getter that
//! hands back `self`). The lattice keys a binding by the name it was declared
//! under, so without this relation a `drop` marks one name dead and every other
//! name stays readable, and a borrowed `p` handed to an `own` parameter as
//! `let b = p; eat(own b)` reads as a gift of the function's own object.
//!
//! | Written | Relation |
//! |---|---|
//! | `let b = a;` | `b` **is** `a` |
//! | `let c = h.n;` | `c` **is** the place `h.n`, and lives **inside** `h` |
//! | `let c = xs[0];`, `let c = h.get();` | `c` lives **inside** `xs`, `h` |
//!
//! Three questions read it: a release asks [`Dependents::released_with`], a
//! transfer asks [`Dependents::names_of`] whose object it hands on, a `share`
//! asks [`Dependents::holder_of`].
//!
//! The relation is **flow-sensitive**, unlike the may-alias relation E0283 reads
//! (`StorageNames`): that one never forgets a rebinding, which would refuse
//! `let old = head; head = head.next; drop old; head.v`, the shape every list
//! pop takes. Here a rebinding moves the one name it writes, a store into a
//! field moves that place alone, and what the other names denoted between them
//! stands. The join of two branches keeps the edges of both.
//!
//! Entry: a declaration, an assignment or a store into a field, with the places
//! the value may be. Exit: the relation at that point of the walk.
//!
//! Which way it errs: a value that is copied (an enum, a string) is followed to
//! the field it was read out of and to no binding, a counted handle states no
//! binding either, and an alias held through an element, a loop variable or a
//! `match` binder is not followed. A missed diagnostic is the side that errs,
//! never a refused program.

mod sources;

use std::collections::HashSet;

use axle_hir_core::ids::LocalId;

use axle_sema_facts::place::result_sources::Containment;
use axle_sema_kernel::dataflow;
use axle_sema_ownership::reach::Reach;

use super::state::BindingKey;

pub(super) use self::sources::{owning_bindings, owns_alone, rebind};

/// A place a value may be read out of, and how the value sits in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Source {
    place: BindingKey,
    held: Containment,
}

impl Source {
    /// The value is the object `place` denotes.
    fn whole(place: BindingKey) -> Self {
        Source {
            place,
            held: Containment::Whole,
        }
    }

    /// The value lives inside what `place` denotes.
    fn inside(place: BindingKey) -> Self {
        Source {
            place,
            held: Containment::Inside,
        }
    }
}

/// Which end of an edge a walk over [`Dependents`] steps to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Toward {
    /// From an owner to the names that read its storage.
    Dependents,
    /// From a name to the bindings whose storage it reads.
    Owners,
}

/// `(dependent, owner)`: `dependent` reads storage that `owner`'s release frees.
/// Two names of one object depend on each other.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(super) struct Dependents {
    edges: HashSet<(BindingKey, BindingKey)>,
}

impl Dependents {
    /// Every binding that reads storage freed when `owner` is released, through
    /// any chain of edges, in a deterministic order.
    pub(super) fn released_with(&self, owner: BindingKey) -> Vec<BindingKey> {
        self.reached_from(owner, Toward::Dependents)
    }

    /// Every binding whose storage `dependent` may be, through any chain of
    /// edges, in a deterministic order: the bindings whose release frees what
    /// `dependent` reads.
    pub(super) fn owners_of(&self, dependent: BindingKey) -> Vec<BindingKey> {
        self.reached_from(dependent, Toward::Owners)
    }

    /// Every other name of the object `binding` denotes: the bindings that hold it
    /// too, and the field places it was read out of.
    ///
    /// A *may* answer: a name of either branch is one after the join.
    pub(super) fn names_of(&self, binding: BindingKey) -> Vec<BindingKey> {
        let released = self.released_with(binding);
        self.owners_of(binding)
            .into_iter()
            .filter(|owner| released.contains(owner))
            .collect()
    }

    /// The bindings a release of the object `given` denotes ends for certain: its
    /// other names, and the names of what its fields hold, at any depth.
    ///
    /// ```text
    ///  let h = t.hold;  let n = h.node;      given `t`:  t.hold ─► h ─► h.node ─► n
    /// ```
    ///
    /// Narrower than [`Self::released_with`], which also holds an element and what
    /// a getter handed out: the object's new owner may have moved those
    /// elsewhere first.
    pub(super) fn names_ended_with(&self, given: BindingKey) -> Vec<BindingKey> {
        let same_object = self.names_of(given);
        let ended = dataflow::propagate([given], |name| {
            let mut gone_with_it = self.names_of(name);
            gone_with_it.extend(self.places_under(name));
            gone_with_it
        });
        // A field place is only the way to the names of what it holds: a read of it is a
        // read of its object, which the gift reports.
        let mut names: Vec<BindingKey> = ended
            .into_iter()
            .filter(|name| *name != given)
            .filter(|name| !name.is_field() || same_object.contains(name))
            .collect();
        names.sort_unstable();
        names
    }

    /// The field places of `holder` some name was read out of.
    fn places_under(&self, holder: BindingKey) -> impl Iterator<Item = BindingKey> + '_ {
        self.edges
            .iter()
            .map(|(_, owner)| *owner)
            .filter(move |place| place.hangs_from(holder))
    }

    /// A binding whose storage `binding` lives inside, when there is one: an
    /// owner `binding` reaches that does not reach `binding` back.
    ///
    /// A second name for a whole object (`let b = a;`) reaches its owner both
    /// ways and is not inside it; a field or an element read into a local
    /// (`let c = o.child;`) reaches `o` one way only.
    pub(super) fn holder_of(&self, binding: BindingKey) -> Option<BindingKey> {
        let same_object = self.names_of(binding);
        self.owners_of(binding)
            .into_iter()
            .find(|owner| !same_object.contains(owner))
    }

    fn reached_from(&self, start: BindingKey, toward: Toward) -> Vec<BindingKey> {
        let mut step = Reach::new();
        for (dependent, owner) in &self.edges {
            let (from, to) = match toward {
                Toward::Dependents => (*owner, *dependent),
                Toward::Owners => (*dependent, *owner),
            };
            step.record(from, [to]);
        }
        let mut reached = step.closure_of([start]);
        reached.remove(&start);
        let mut reached: Vec<BindingKey> = reached.into_iter().collect();
        reached.sort_unstable();
        reached
    }

    /// `binding` now holds a value that may be the storage of `sources`.
    ///
    /// The edges the old value stated end, unless the new value is read out of
    /// the old one (`cursor = cursor.next`), which stays inside whatever the
    /// cursor was inside. A field of the old object is not a field of the new
    /// one, so the places under `binding` end with it.
    pub(super) fn rebind(&mut self, binding: BindingKey, sources: &[Source]) {
        let of_itself = |place: BindingKey| place == binding || place.hangs_from(binding);
        let (own, others): (Vec<Source>, Vec<Source>) =
            sources.iter().partition(|source| of_itself(source.place));
        let still_inside = match own.is_empty() {
            true => Vec::new(),
            false => self.direct_owners(binding),
        };
        self.retire(of_itself);
        for owner in still_inside.into_iter().filter(|owner| !of_itself(*owner)) {
            self.edges.insert((binding, owner));
        }
        for source in others {
            self.link(binding, source);
        }
    }

    /// The places one edge away from `dependent`.
    fn direct_owners(&self, dependent: BindingKey) -> Vec<BindingKey> {
        self.edges
            .iter()
            .filter(|(from, _)| *from == dependent)
            .map(|(_, owner)| *owner)
            .collect()
    }

    /// State that `binding` reads `source`, both ways when they are one object.
    fn link(&mut self, binding: BindingKey, source: Source) {
        self.edges.insert((binding, source.place));
        match source.held {
            Containment::Whole => {
                self.edges.insert((source.place, binding));
            }
            Containment::Inside => {}
        }
    }

    /// A store put another object in the field `place`: the names of the old one
    /// denote what the field held, not what it holds.
    pub(super) fn refill(&mut self, place: BindingKey) {
        self.retire(|key| key == place || key.is_inside_field(place));
    }

    /// End every edge that names one of `locals`, or a field of one: their scope
    /// is over.
    pub(super) fn forget_locals(&mut self, locals: &[LocalId]) {
        self.retire(|key| key.is_local_or_field_of(locals));
    }

    /// `name` no longer denotes its object, and the object's other names stay names
    /// of one another.
    fn forget_name(&mut self, name: BindingKey) {
        self.retire(|key| key == name);
    }

    /// Take the places `gone` accepts out of the relation, and keep what the
    /// others stated through them: after `let t = p; let b = t;`, `b` is still
    /// `p` once `t` holds something else.
    fn retire(&mut self, gone: impl Fn(BindingKey) -> bool) {
        let retired: HashSet<BindingKey> = self
            .edges
            .iter()
            .flat_map(|(dependent, owner)| [*dependent, *owner])
            .filter(|key| gone(*key))
            .collect();
        for key in retired {
            self.retire_one(key);
        }
    }

    fn retire_one(&mut self, gone: BindingKey) {
        let dependents: Vec<BindingKey> = self
            .edges
            .iter()
            .filter(|(_, owner)| *owner == gone)
            .map(|(dependent, _)| *dependent)
            .collect();
        let owners = self.direct_owners(gone);
        self.edges
            .retain(|(dependent, owner)| *dependent != gone && *owner != gone);
        for dependent in dependents {
            let through = owners.iter().filter(|owner| **owner != dependent);
            self.edges.extend(through.map(|owner| (dependent, *owner)));
        }
    }

    /// The edges of both branches: either path may have stated them.
    pub(super) fn union(&self, other: &Dependents) -> Dependents {
        Dependents {
            edges: self.edges.union(&other.edges).copied().collect(),
        }
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod field_source_tests;
#[cfg(test)]
mod source_tests;
