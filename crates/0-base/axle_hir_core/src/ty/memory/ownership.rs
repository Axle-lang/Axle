//! What a type says about **who may release** what it names.
//!
//! Its neighbour `wrappers::peel` answers shape questions — which class is in
//! here, what does this array hold — by walking through every wrapper alike.
//! The question here is a different one and gets a different answer for the
//! same type: `Shared<Point>` *is* a `Point` and is *not* one holder's to free.
//! Keeping the two apart is the point of the split, because a consumer that
//! reaches for the shape answer to decide a release gets a double free and the
//! call site reads correct.
//!
//! Entry: a type as sema built it. Exit: a verdict about ownership, never about
//! layout.

use crate::ids::TypeId;
use crate::ty::HirType;

impl HirType {
    /// `true` for a reference to a heap object of a class: a value a second
    /// name may hold without owing a release, since the object's owner keeps
    /// it. A struct value is a copy of its fields, so a second name on one is a
    /// second holder of what they own, and is not one.
    pub fn is_class_reference(&self) -> bool {
        self.directly_owned_user().is_some()
    }

    /// The user type an `own T` slot owns, when `T` is that type itself.
    ///
    /// `None` for an owned trait object, whose concrete class nothing here names,
    /// for a nullable, and for every counted, lent or arena handle: a reader that
    /// lays the object out or runs its destructor needs the class to be certain.
    #[allow(clippy::wildcard_enum_match_arm)] // one nesting is asked for, and a new shape is not it
    pub fn directly_owned_user(&self) -> Option<TypeId> {
        match self {
            HirType::HeapOwned(inner) => match inner.as_ref() {
                HirType::User(id) => Some(*id),
                _ => None,
            },
            _ => None,
        }
    }

    /// The class this type names **when a single holder owns it** — `T` for
    /// `T` and for `own T`, `None` for every other shape.
    ///
    /// The wrappers it refuses are the ones that say somebody else has a say.
    /// `Shared<T>` and `Weak<T>` are co-owned, so a scope-exit release would
    /// free an object a live co-owner still names. `T&` borrows. `T | null` may
    /// carry no object at all, and a release taking a raw handle has no null to
    /// skip. An `ArenaRef` is the arena's, released by resetting it.
    ///
    /// Which way conservative runs: towards **leaking**. Each refusal costs a
    /// release that will not happen; granting one wrongly is a double free.
    ///
    /// Read by `drop_insertion`, where an owned class returned by a call
    /// arrives as `own T` while the local that binds it is declared `T` — so a
    /// predicate asking only for the bare shape sees neither the return nor the
    /// leak it causes.
    pub fn sole_owned_class_id(&self) -> Option<TypeId> {
        match self {
            HirType::User(id) | HirType::TraitObject { trait_id: id, .. } => Some(*id),
            // `own (own T)` is not a shape sema builds; answering through it
            // costs nothing and states the rule rather than a nesting depth.
            HirType::HeapOwned(inner) => inner.sole_owned_class_id(),
            HirType::HeapShared(_)
            | HirType::HeapWeak(_)
            | HirType::Borrow(_)
            | HirType::Nullable(_)
            | HirType::ArenaRef(..)
            | HirType::Bounded { .. }
            | HirType::I8
            | HirType::I16
            | HirType::I32
            | HirType::I64
            | HirType::U8
            | HirType::U16
            | HirType::U32
            | HirType::U64
            | HirType::F32
            | HirType::F64
            | HirType::Bool
            | HirType::Char
            | HirType::Unit
            | HirType::Error
            | HirType::String
            | HirType::Array { .. }
            | HirType::Tuple(_)
            | HirType::Function(_)
            | HirType::Future(_)
            | HirType::Range(_)
            | HirType::Vec { .. }
            | HirType::Ptr(_)
            | HirType::TypeParam(_) => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The two shapes a single holder owns. The `own` wrapper is the one a
    /// class-typed call result carries, and reading only the bare spelling is
    /// what left a handle minted by `accept()` released by nobody.
    #[test]
    fn test_sole_owned_class_id_answers_for_a_bare_and_an_owned_class() {
        let id = TypeId::new(7);
        assert_eq!(HirType::User(id).sole_owned_class_id(), Some(id));
        assert_eq!(
            HirType::HeapOwned(Box::new(HirType::User(id))).sole_owned_class_id(),
            Some(id)
        );
    }

    /// Only `own T` over the type itself: the object behind anything else is of a
    /// class the slot does not name, or somebody else's.
    #[test]
    fn test_directly_owned_user_answers_for_one_nesting_alone() {
        let id = TypeId::new(7);
        let class = || Box::new(HirType::User(id));
        assert_eq!(HirType::HeapOwned(class()).directly_owned_user(), Some(id));

        let types = [
            HirType::User(id),
            HirType::HeapShared(class()),
            HirType::HeapWeak(class()),
            HirType::Borrow(class()),
            HirType::Nullable(Box::new(HirType::HeapOwned(class()))),
            HirType::HeapOwned(Box::new(HirType::Nullable(class()))),
            HirType::HeapOwned(Box::new(HirType::I32)),
        ];
        for ty in types {
            assert_eq!(ty.directly_owned_user(), None, "{ty:?}");
            assert!(!ty.is_class_reference(), "{ty:?}");
        }
    }

    /// The co-owned and borrowing wrappers, which a scope must not release —
    /// the direction that double-frees, so each is named rather than covered
    /// by a default.
    #[test]
    fn test_sole_owned_class_id_refuses_every_shape_another_holder_has_a_say_in() {
        let id = TypeId::new(7);
        let class = || Box::new(HirType::User(id));
        for ty in [
            HirType::HeapShared(class()),
            HirType::HeapWeak(class()),
            HirType::Borrow(class()),
            HirType::Nullable(class()),
        ] {
            assert_eq!(
                ty.sole_owned_class_id(),
                None,
                "{ty:?} is not one holder's to release"
            );
        }
    }

    /// A non-class shape names no class to own.
    #[test]
    fn test_sole_owned_class_id_answers_none_for_a_non_class_shape() {
        assert_eq!(HirType::I64.sole_owned_class_id(), None);
        assert_eq!(HirType::String.sole_owned_class_id(), None);
        assert_eq!(
            HirType::Future(Box::new(HirType::User(TypeId::new(7)))).sole_owned_class_id(),
            None
        );
    }
}
