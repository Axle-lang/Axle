//! Which class each name of one function holds, so a field store kills only the
//! relations over objects it can reach.
//!
//! A store into `o.f` typed against class `O` fills that slot in every object an
//! `O`-typed name may hold. Another name reaches the same object only if its
//! class and `O` may be one object ([`HirProgram::may_be_one_object`]); an
//! unrelated class lays out another field at that index, and a store into it
//! leaves the name's relations alone. That is what keeps a store into
//! `self.entries[k].value` from erasing what the map knows about its own `cap`.
//!
//! Entry: one function and its program. Exit: an owned table, since a solved
//! body outlives the borrow of the program it was built from.
//!
//! Which way it errs: a name whose class is unknown, and a pair of classes the
//! table never compared, read as reachable, so the relation is killed and the
//! check kept.

use std::collections::{HashMap, HashSet};

use axle_hir::visitor::{walk_hir_expr, HirVisit};
use axle_hir::{ExprWrite, HirExpr, HirExprKind, HirFunction, HirLValue, HirProgram, TypeId};

use super::terms::Place;
use super::ty_facts::class_of;

/// The object a term is rooted at, as a store's reach is asked of it.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Rooting {
    /// The receiver of the method: `self.f`.
    SelfRooted,
    /// A bare local or parameter: `p.f`, `p.size()`.
    Place(Place),
}

/// The class each name of one function holds, and the store classes proven
/// unable to reach it.
#[derive(Debug, Default)]
pub(crate) struct FieldClasses {
    /// The receiver's class, for a method.
    receiver: Option<TypeId>,
    /// The class of every local and parameter whose type names one.
    places: HashMap<Place, TypeId>,
    /// `(store class, name class)` pairs that share no object.
    unrelated: HashSet<(TypeId, TypeId)>,
}

impl FieldClasses {
    /// The table of `function`: the class of each of its names, compared with
    /// the class of every field store and field address the body makes.
    pub(crate) fn of(program: &HirProgram, function: &HirFunction) -> Self {
        let params = function
            .params
            .iter()
            .filter_map(|p| Some((Place::Param(p.id.0), class_of(&p.ty)?)));
        let locals = function
            .locals
            .iter()
            .filter_map(|l| Some((Place::Local(l.id.0), class_of(&l.ty)?)));
        let places: HashMap<Place, TypeId> = params.chain(locals).collect();
        let receiver = function.kind.class();
        let held: HashSet<TypeId> = places.values().copied().chain(receiver).collect();
        let mut stores = StoreClasses {
            origins: HashSet::new(),
        };
        stores.visit_block(&function.body);
        let unrelated = stores
            .origins
            .iter()
            .flat_map(|&origin| held.iter().map(move |&class| (origin, class)))
            .filter(|&(origin, class)| !program.may_be_one_object(origin, class))
            .collect();
        FieldClasses {
            receiver,
            places,
            unrelated,
        }
    }

    /// Whether a store typed against `origin` may land in the object `rooting`
    /// names.
    pub(crate) fn may_reach(&self, origin: TypeId, rooting: Rooting) -> bool {
        let class = match rooting {
            Rooting::SelfRooted => self.receiver,
            Rooting::Place(place) => self.places.get(&place).copied(),
        };
        class.is_none_or(|class| !self.unrelated.contains(&(origin, class)))
    }
}

/// The classes every field store and every field address of a body is typed
/// against.
struct StoreClasses {
    origins: HashSet<TypeId>,
}

impl HirVisit for StoreClasses {
    fn visit_expr(&mut self, e: &HirExpr) {
        match e.kind.write() {
            Some(ExprWrite::Place(HirLValue::Field { origin, .. })) => {
                self.origins.insert(*origin);
            }
            Some(ExprWrite::AddrOf(inner)) => {
                if let HirExprKind::Field(f) | HirExprKind::SafeField(f) = &inner.kind {
                    self.origins.insert(f.origin);
                }
            }
            Some(ExprWrite::Place(_)) | None => {}
        }
        walk_hir_expr(self, e);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAP: TypeId = TypeId::new(1);
    const ENTRY: TypeId = TypeId::new(2);

    fn table(unrelated: &[(TypeId, TypeId)]) -> FieldClasses {
        FieldClasses {
            receiver: Some(MAP),
            places: HashMap::from([(Place::Local(3), MAP), (Place::Local(4), ENTRY)]),
            unrelated: unrelated.iter().copied().collect(),
        }
    }

    /// A store into an unrelated class reaches neither `self` nor a name of the
    /// other class; it still reaches a name of its own class.
    #[test]
    fn test_may_reach_an_unrelated_store_spares_the_other_class() {
        let t = table(&[(ENTRY, MAP)]);
        assert!(!t.may_reach(ENTRY, Rooting::SelfRooted));
        assert!(!t.may_reach(ENTRY, Rooting::Place(Place::Local(3))));
        assert!(t.may_reach(ENTRY, Rooting::Place(Place::Local(4))));
    }

    /// A name of unknown class, and a pair never compared, read as reachable.
    #[test]
    fn test_may_reach_unknown_class_or_uncompared_pair_is_reachable() {
        let t = table(&[]);
        assert!(t.may_reach(ENTRY, Rooting::SelfRooted));
        assert!(t.may_reach(ENTRY, Rooting::Place(Place::Param(9))));
    }

    /// Given the classes, a store into another class's field at the same index
    /// kills none of this class's terms, and still kills its own class's.
    /// Reddens when the kill reads the index alone, which cost a map its `cap`
    /// relations at every store into one of its entries.
    #[test]
    fn test_kill_keys_store_into_an_unrelated_class_spares_its_terms() {
        use super::super::terms::{KeyMap, Overwrite, Term};
        let mut keys = KeyMap::new();
        let mine = [
            Term::Field(0),
            Term::PlaceField(Place::Local(3), 0),
            Term::ContainerSize(Place::Local(3)),
        ];
        let theirs = Term::PlaceField(Place::Local(4), 0);
        for t in mine.iter().copied().chain([theirs]) {
            keys.intern(t).expect("four terms fit");
        }
        let into_entry = Overwrite::Field(axle_hir::FieldSlot {
            origin: ENTRY,
            index: 0,
        });
        let killed = keys.kill_keys(into_entry, Some(&table(&[(ENTRY, MAP)])));
        assert_eq!(killed, vec![keys.get(theirs).expect("interned")]);
        let by_index_alone = keys.kill_keys(into_entry, None);
        assert_eq!(by_index_alone.len(), 4);
    }
}
