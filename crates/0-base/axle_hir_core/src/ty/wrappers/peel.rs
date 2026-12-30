//! Wrapper-peeling helpers on [`HirType`].
//!
//! Every method preserves the exhaustive-match discipline (no `_`
//! arm) so adding a new `HirType` variant forces a compile-time
//! decision per peeler.

use crate::ids::TypeId;
use crate::ty::HirType;

impl HirType {
    /// Peel pointer / nullable / arena wrappers down to the underlying
    /// class id, if any. Returns `None` for primitives, tuples, arrays,
    /// function types, … — surfaces a "this isn't a class shape" without
    /// the caller doing the match itself.
    pub fn peel_class_id(&self) -> Option<TypeId> {
        match self {
            HirType::User(id) | HirType::TraitObject { trait_id: id, .. } => Some(*id),
            HirType::HeapOwned(inner)
            | HirType::HeapShared(inner)
            | HirType::HeapWeak(inner)
            | HirType::Borrow(inner)
            | HirType::Nullable(inner) => inner.peel_class_id(),
            HirType::ArenaRef(inner, _) => inner.peel_class_id(),
            HirType::Bounded { .. }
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

    /// [`Self::peel_class_id`], looking through `ptr<T>` as well, wherever the
    /// pointer sits among the wrappers.
    ///
    /// For a question about the object reached: a raw pointer to a container is
    /// still a container there, however the callee spells its parameter.
    #[allow(clippy::wildcard_enum_match_arm)] // every non-wrapper shape is `peel_class_id`'s to answer
    pub fn pointee_class_id(&self) -> Option<TypeId> {
        match self {
            HirType::Ptr(Some(inner))
            | HirType::HeapOwned(inner)
            | HirType::HeapShared(inner)
            | HirType::HeapWeak(inner)
            | HirType::Borrow(inner)
            | HirType::Nullable(inner)
            | HirType::ArenaRef(inner, _) => inner.pointee_class_id(),
            _ => self.peel_class_id(),
        }
    }

    /// The class id under pointer, nullable and arena wrappers, looking through
    /// a `Future` or `Range` as well: `Future<Node>` and `Range<Node>` name
    /// `Node`. [`Self::peel_class_id`] stops at both, because neither is itself
    /// a class shape.
    #[allow(clippy::wildcard_enum_match_arm)] // every non-wrapper shape is `peel_class_id`'s to answer
    pub fn peel_class_id_through_future(&self) -> Option<TypeId> {
        match self {
            HirType::Future(inner) | HirType::Range(inner) => inner.peel_class_id_through_future(),
            other => other.peel_class_id(),
        }
    }

    /// The class id of a `HeapOwned<class>` object that is never null (`None` for a
    /// primitive / buffer / shared / borrow type).
    ///
    /// [`Self::is_heap_owned_object`] accepts a nullable one too, wherever the `null`
    /// is written. This one leaves it out, for a caller that must keep a nullable owned
    /// field's child on the heap.
    pub fn owned_object_class(&self) -> Option<TypeId> {
        match self {
            HirType::HeapOwned(inner) if matches!(**inner, HirType::Nullable(_)) => None,
            HirType::HeapOwned(inner) => inner.peel_class_id(),
            HirType::User(_)
            | HirType::TraitObject { .. }
            | HirType::HeapShared(_)
            | HirType::HeapWeak(_)
            | HirType::Borrow(_)
            | HirType::Nullable(_)
            | HirType::ArenaRef(_, _)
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

    /// `true` for a `HeapOwned<class>` object value — a single owned heap
    /// instance whose container field releases it with `libc::free`. Excludes
    /// `HeapOwned<primitive>` array buffers (no class id) and `HeapShared` /
    /// arena / borrow wrappers.
    ///
    /// A `T | null` over such an object is one too: the container releases a
    /// nullable owned field with the same `free`, under a null guard.
    pub fn is_heap_owned_object(&self) -> bool {
        let owner = self.peel_nullable();
        matches!(owner, HirType::HeapOwned(_)) && owner.peel_class_id().is_some()
    }

    /// The `T` of a `Future<T>`; `None` for every other shape.
    #[allow(clippy::wildcard_enum_match_arm)] // one shape is asked for, and a new one is not a future
    pub fn future_value(&self) -> Option<&HirType> {
        match self {
            HirType::Future(value) => Some(value),
            _ => None,
        }
    }

    /// The type a consumer reads once the call typed `self` is over: the `T` of a
    /// `Future<T>`, which a machine answers with, and the type itself for a call
    /// that returns its value directly.
    pub fn awaited_value(&self) -> &HirType {
        self.future_value().unwrap_or(self)
    }

    /// `T | null` for a `T`, the type itself when it is nullable already.
    pub fn or_null(self) -> HirType {
        match matches!(self, HirType::Nullable(_)) {
            true => self,
            false => HirType::Nullable(Box::new(self)),
        }
    }

    /// The non-null projection of a `Nullable<T>` — `T` for `T | null`, the
    /// type itself for every other shape. A safe-navigation (`?.`) else-branch
    /// has proven the receiver non-null, so its member lowers against `T`, not
    /// `T | null`. Strips exactly one `Nullable` layer (`Nullable` never wraps
    /// a `Nullable`, so no deeper peeling can arise).
    pub fn peel_nullable(&self) -> &HirType {
        match self {
            HirType::Nullable(inner) => inner,
            HirType::User(_)
            | HirType::TraitObject { .. }
            | HirType::HeapOwned(_)
            | HirType::HeapShared(_)
            | HirType::HeapWeak(_)
            | HirType::Borrow(_)
            | HirType::ArenaRef(_, _)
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
            | HirType::TypeParam(_) => self,
        }
    }

    /// `true` when the type is the `string` buffer or its `string | null` lift —
    /// the two shapes a message view can take. The lift changes the slot's shape,
    /// not where the buffer came from.
    pub fn carries_string(&self) -> bool {
        self.peel_nullable().is_string()
    }

    /// The type arguments a **trait application** wrote for `trait_id` —
    /// `Source<i32>` yields `[i32]` for `Source` — or `None` for a bare trait
    /// reference (which wrote none), for another trait, and for every non-trait
    /// shape.
    ///
    /// This is what a call through the value binds the contract's
    /// `TypeParam(i)` slots with. A wrapper is transparent, exactly as for
    /// [`Self::peel_class_id`]: the arguments describe the value it names.
    pub fn trait_args_of(&self, trait_id: TypeId) -> Option<&[HirType]> {
        match self {
            HirType::TraitObject { trait_id: id, args } if *id == trait_id => Some(args),
            HirType::HeapOwned(inner)
            | HirType::HeapShared(inner)
            | HirType::HeapWeak(inner)
            | HirType::Borrow(inner)
            | HirType::Nullable(inner) => inner.trait_args_of(trait_id),
            HirType::ArenaRef(inner, _) => inner.trait_args_of(trait_id),
            // An application of *another* trait: this value's arguments say
            // nothing about the contract being asked for.
            HirType::TraitObject { .. } => None,
            HirType::User(_)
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

    /// Like [`Self::peel_class_id`] but additionally transparent through
    /// `Array` layers, interleaved with the pointer/nullable/arena
    /// wrappers: `Shared<Node[]>`, `Node[]`, and `Node` all peel to
    /// `Node`. Read by the thread-locality analysis, which classifies a
    /// class's owned fields (a field may be an array of classes). Ordinary
    /// class-id resolution wants [`Self::peel_class_id`] — an array is not
    /// itself a class shape.
    pub fn peel_class_id_through_array(&self) -> Option<TypeId> {
        match self {
            HirType::User(id) | HirType::TraitObject { trait_id: id, .. } => Some(*id),
            HirType::HeapOwned(inner)
            | HirType::HeapShared(inner)
            | HirType::HeapWeak(inner)
            | HirType::Borrow(inner)
            | HirType::Nullable(inner) => inner.peel_class_id_through_array(),
            HirType::ArenaRef(inner, _) => inner.peel_class_id_through_array(),
            HirType::Array { elem, .. } => elem.peel_class_id_through_array(),
            HirType::Bounded { .. }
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
            | HirType::Tuple(_)
            | HirType::Function(_)
            | HirType::Future(_)
            | HirType::Range(_)
            | HirType::Vec { .. }
            | HirType::Ptr(_)
            | HirType::TypeParam(_) => None,
        }
    }

    /// Rebuild this type with its underlying class id replaced by `id`,
    /// preserving the pointer / nullable / arena wrapper shape. The dual
    /// of [`Self::peel_class_id`]: where that reads the class id out,
    /// this writes a new one in. Used by `is`-narrowing to view a proven
    /// binding at its narrowed subclass while keeping its ownership
    /// wrapper (`HeapOwned<Biome>` → `HeapOwned<Dirt>`). A non-class
    /// shape is returned unchanged.
    pub fn with_class_id(&self, id: TypeId) -> HirType {
        match self {
            // A narrowed view is the class itself; the arguments describe a
            // contract it no longer reads.
            HirType::User(_) | HirType::TraitObject { .. } => HirType::User(id),
            HirType::HeapOwned(inner) => HirType::HeapOwned(Box::new(inner.with_class_id(id))),
            HirType::HeapShared(inner) => HirType::HeapShared(Box::new(inner.with_class_id(id))),
            HirType::HeapWeak(inner) => HirType::HeapWeak(Box::new(inner.with_class_id(id))),
            HirType::Borrow(inner) => HirType::Borrow(Box::new(inner.with_class_id(id))),
            HirType::Nullable(inner) => HirType::Nullable(Box::new(inner.with_class_id(id))),
            HirType::ArenaRef(inner, arena) => {
                HirType::ArenaRef(Box::new(inner.with_class_id(id)), *arena)
            }
            HirType::Bounded { .. }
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
            | HirType::TypeParam(_) => self.clone(),
        }
    }

    /// Recursively strip every memory-aware pointer wrapper
    /// (`HeapOwned` / `HeapShared` / `Borrow` / `ArenaRef`) and
    /// return the addressable root underneath — typically `User`,
    /// `Array`, `Tuple`, `Nullable`, or a primitive. **Does not
    /// peel `Nullable`**: that is a value-level option carrying
    /// its own runtime tag, not a memory indirection. Callers
    /// that need to look through `Nullable` (e.g. RTTI on
    /// `Nullable<Foo>` to recover the class id) should recurse
    /// into the inner type explicitly after calling this method.
    pub fn peel_to_addressable_root(&self) -> &HirType {
        match self {
            HirType::HeapOwned(inner)
            | HirType::HeapShared(inner)
            | HirType::HeapWeak(inner)
            | HirType::Borrow(inner)
            | HirType::ArenaRef(inner, _) => inner.peel_to_addressable_root(),
            // Every other variant is the addressable root: an
            // exhaustive list — wildcard would silently absorb
            // future variants and break the strict workspace lint.
            HirType::Bounded { .. }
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
            | HirType::String
            | HirType::Array { .. }
            | HirType::Tuple(_)
            | HirType::Function(_)
            | HirType::Future(_)
            | HirType::Nullable(_)
            | HirType::Range(_)
            | HirType::Vec { .. }
            | HirType::User(_)
            | HirType::TraitObject { .. }
            | HirType::Error
            | HirType::Ptr(_)
            | HirType::TypeParam(_) => self,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ids::ArenaId;
    use crate::positions::TypeParamIndex;
    use crate::ty::ArraySize;

    /// The class the `Future` / `Range` peeling tests name.
    const NAMED_CLASS: TypeId = TypeId::new(3);

    fn cls() -> HirType {
        HirType::User(TypeId::new(7))
    }

    fn other() -> HirType {
        HirType::User(TypeId::new(9))
    }

    fn arr(elem: HirType) -> HirType {
        HirType::Array {
            elem: Box::new(elem),
            size: ArraySize::Dynamic,
        }
    }

    fn arena(inner: HirType) -> HirType {
        HirType::ArenaRef(Box::new(inner), ArenaId::new(0))
    }

    fn owned(inner: HirType) -> HirType {
        HirType::HeapOwned(Box::new(inner))
    }

    #[test]
    fn test_owned_object_class_names_the_class_of_a_non_nullable_owned_object() {
        assert_eq!(owned(cls()).owned_object_class(), Some(TypeId::new(7)));
        assert_eq!(
            HirType::Nullable(Box::new(owned(cls()))).owned_object_class(),
            None
        );
        assert_eq!(
            owned(HirType::Nullable(Box::new(cls()))).owned_object_class(),
            None
        );
        assert_eq!(owned(HirType::I32).owned_object_class(), None);
        assert_eq!(
            HirType::HeapShared(Box::new(cls())).owned_object_class(),
            None
        );
    }

    #[test]
    fn test_is_heap_owned_object_reads_through_a_nullable_but_not_a_buffer() {
        assert!(owned(cls()).is_heap_owned_object());
        assert!(HirType::Nullable(Box::new(owned(cls()))).is_heap_owned_object());
        assert!(owned(HirType::Nullable(Box::new(cls()))).is_heap_owned_object());
        assert!(!owned(HirType::I32).is_heap_owned_object());
        assert!(!HirType::HeapShared(Box::new(cls())).is_heap_owned_object());
        assert!(!cls().is_heap_owned_object());
    }

    /// One wrapper constructor, named so a failure says which.
    type Wrapper = (&'static str, fn(HirType) -> HirType);

    /// Every wrapper that holds exactly one type, as a constructor.
    fn wrappers() -> Vec<Wrapper> {
        vec![
            ("HeapOwned", |t| HirType::HeapOwned(Box::new(t))),
            ("HeapShared", |t| HirType::HeapShared(Box::new(t))),
            ("HeapWeak", |t| HirType::HeapWeak(Box::new(t))),
            ("Borrow", |t| HirType::Borrow(Box::new(t))),
            ("Nullable", |t| HirType::Nullable(Box::new(t))),
        ]
    }

    /// Shapes that are not a class however deep you look.
    fn non_class() -> Vec<HirType> {
        vec![
            HirType::I8,
            HirType::I32,
            HirType::I64,
            HirType::F64,
            HirType::Bool,
            HirType::Char,
            HirType::Unit,
            HirType::String,
            HirType::Error,
            HirType::Tuple(vec![HirType::I64].into()),
            HirType::TypeParam(TypeParamIndex::new(0)),
            HirType::Ptr(None),
        ]
    }

    // ── peel_class_id ───────────────────────────────────────────────────────

    #[test]
    fn test_peel_class_id_answers_for_a_bare_class() {
        assert_eq!(cls().peel_class_id(), Some(TypeId::new(7)));
    }

    /// Every single-type wrapper is transparent to the class underneath.
    #[test]
    fn test_peel_class_id_sees_through_every_wrapper() {
        for (name, wrap) in wrappers() {
            assert_eq!(
                wrap(cls()).peel_class_id(),
                Some(TypeId::new(7)),
                "{name} must be transparent"
            );
        }
        assert_eq!(arena(cls()).peel_class_id(), Some(TypeId::new(7)));
    }

    /// And through a stack of them, which is what a `Shared<T>` field of a
    /// nullable owned local actually looks like.
    #[test]
    fn test_peel_class_id_sees_through_stacked_wrappers() {
        let t = HirType::Nullable(Box::new(HirType::HeapShared(Box::new(arena(cls())))));
        assert_eq!(t.peel_class_id(), Some(TypeId::new(7)));
    }

    #[test]
    fn test_peel_class_id_declines_every_non_class_shape() {
        for t in non_class() {
            assert_eq!(t.peel_class_id(), None, "{t:?} is not a class");
        }
    }

    /// **The contrast that matters.** An array *of* a class is not a class, and
    /// the sibling peeler below is the one that says otherwise.
    #[test]
    fn test_peel_class_id_stops_at_an_array() {
        assert_eq!(arr(cls()).peel_class_id(), None);
        assert_eq!(
            arr(cls()).peel_class_id_through_array(),
            Some(TypeId::new(7)),
            "the through-array sibling is exactly the difference"
        );
    }

    /// A `Ptr` is not peeled by this one either — `peel_pointer` is.
    #[test]
    fn test_peel_class_id_stops_at_a_pointer() {
        assert_eq!(HirType::Ptr(Some(Box::new(cls()))).peel_class_id(), None);
    }

    // ── peel_class_id_through_array ─────────────────────────────────────────

    #[test]
    fn test_peel_class_id_through_array_sees_through_nesting() {
        assert_eq!(
            arr(arr(cls())).peel_class_id_through_array(),
            Some(TypeId::new(7)),
            "an array of arrays of classes is still about that class"
        );
    }

    #[test]
    fn test_peel_class_id_through_array_declines_an_array_of_primitives() {
        assert_eq!(arr(HirType::I64).peel_class_id_through_array(), None);
    }

    #[test]
    fn test_peel_class_id_through_array_mixes_wrappers_and_arrays() {
        let t = HirType::Nullable(Box::new(arr(HirType::HeapOwned(Box::new(cls())))));
        assert_eq!(t.peel_class_id_through_array(), Some(TypeId::new(7)));
    }

    /// The two agree wherever no array is involved — the sibling is a widening,
    /// not a different answer.
    #[test]
    fn test_the_two_class_peelers_agree_without_an_array() {
        for (_, wrap) in wrappers() {
            let t = wrap(cls());
            assert_eq!(t.peel_class_id(), t.peel_class_id_through_array());
        }
        for t in non_class() {
            assert_eq!(t.peel_class_id(), t.peel_class_id_through_array());
        }
    }

    // ── or_null ─────────────────────────────────────────────────────────────

    #[test]
    fn test_or_null_adds_one_layer_and_peeling_takes_it_back() {
        for present in non_class() {
            let nullable = present.clone().or_null();
            assert_eq!(nullable, HirType::Nullable(Box::new(present.clone())));
            assert_eq!(*nullable.peel_nullable(), present);
        }
    }

    #[test]
    fn test_or_null_of_a_nullable_is_itself() {
        let nullable = cls().or_null();
        assert_eq!(nullable.clone().or_null(), nullable);
    }

    // ── peel_nullable ───────────────────────────────────────────────────────

    #[test]
    fn test_peel_nullable_strips_the_null() {
        let t = HirType::Nullable(Box::new(cls()));
        assert_eq!(*t.peel_nullable(), cls());
    }

    /// Exactly one layer, and the type itself when there is none — a
    /// safe-navigation else-branch lowers against `T`, not `T | null`.
    #[test]
    fn test_peel_nullable_is_the_identity_on_everything_else() {
        for t in non_class() {
            assert_eq!(*t.clone().peel_nullable(), t);
        }
        assert_eq!(*cls().peel_nullable(), cls());
        assert_eq!(*arr(cls()).peel_nullable(), arr(cls()));
    }

    /// A wrapper *around* a nullable is not peeled — only the outermost layer,
    /// and only if it is the nullable.
    #[test]
    fn test_peel_nullable_does_not_reach_inside_another_wrapper() {
        let t = HirType::HeapOwned(Box::new(HirType::Nullable(Box::new(cls()))));
        assert_eq!(*t.clone().peel_nullable(), t);
    }

    // ── with_class_id ───────────────────────────────────────────────────────

    /// Substituting the id keeps the wrapper chain exactly as it was.
    #[test]
    fn test_with_class_id_rebuilds_the_same_wrappers() {
        for (name, wrap) in wrappers() {
            let before = wrap(cls());
            let after = before.with_class_id(TypeId::new(9));
            assert_eq!(after, wrap(other()), "{name} must be rebuilt as it was");
        }
    }

    /// And it round-trips with the peeler: substitute, then read back.
    #[test]
    fn test_with_class_id_round_trips_through_peel_class_id() {
        let t = HirType::Nullable(Box::new(HirType::HeapShared(Box::new(cls()))));
        let swapped = t.with_class_id(TypeId::new(9));
        assert_eq!(swapped.peel_class_id(), Some(TypeId::new(9)));
    }

    /// A shape with no class in it comes back unchanged rather than becoming
    /// one — substitution is not construction.
    #[test]
    fn test_with_class_id_leaves_a_non_class_alone() {
        for t in non_class() {
            assert_eq!(t.clone().with_class_id(TypeId::new(9)), t);
        }
    }

    // ── peel_to_addressable_root ────────────────────────────────────────────

    /// The heap wrappers are addressing, not shape: they are stripped.
    #[test]
    fn test_peel_to_addressable_root_strips_the_heap_wrappers() {
        for wrap in [
            HirType::HeapOwned as fn(Box<HirType>) -> HirType,
            HirType::HeapShared,
            HirType::HeapWeak,
            HirType::Borrow,
        ] {
            let t = wrap(Box::new(HirType::I64));
            assert_eq!(*t.peel_to_addressable_root(), HirType::I64);
        }
        assert_eq!(
            *arena(HirType::I64).peel_to_addressable_root(),
            HirType::I64
        );
    }

    /// **A nullable is a shape, not an addressing layer** — this one stops where
    /// `peel_class_id` goes on, and the pair is the whole reason both exist.
    #[test]
    fn test_peel_to_addressable_root_stops_at_a_nullable() {
        let t = HirType::Nullable(Box::new(cls()));
        assert_eq!(*t.clone().peel_to_addressable_root(), t);
        assert_eq!(t.peel_class_id(), Some(TypeId::new(7)));
    }

    #[test]
    fn test_peel_to_addressable_root_is_the_identity_on_a_root() {
        for t in non_class() {
            assert_eq!(*t.clone().peel_to_addressable_root(), t);
        }
        assert_eq!(*arr(cls()).peel_to_addressable_root(), arr(cls()));
    }

    #[test]
    fn test_peel_to_addressable_root_strips_a_whole_stack() {
        let t = HirType::HeapOwned(Box::new(HirType::Borrow(Box::new(arena(cls())))));
        assert_eq!(*t.peel_to_addressable_root(), cls());
    }

    // ── peel_pointer ────────────────────────────────────────────────────────

    #[test]
    fn test_peel_pointer_answers_for_every_pointer_shape() {
        for wrap in [
            HirType::HeapOwned as fn(Box<HirType>) -> HirType,
            HirType::HeapShared,
            HirType::HeapWeak,
            HirType::Borrow,
        ] {
            assert_eq!(wrap(Box::new(cls())).peel_pointer(), Some(&cls()));
        }
        assert_eq!(arena(cls()).peel_pointer(), Some(&cls()));
        assert_eq!(
            HirType::Ptr(Some(Box::new(cls()))).peel_pointer(),
            Some(&cls())
        );
    }

    /// An untyped pointer points at nothing this can name.
    #[test]
    fn test_peel_pointer_declines_an_opaque_pointer() {
        assert_eq!(HirType::Ptr(None).peel_pointer(), None);
    }

    /// One layer only: it answers what the pointer holds, it does not chase.
    #[test]
    fn test_peel_pointer_strips_exactly_one_layer() {
        let t = HirType::HeapOwned(Box::new(HirType::HeapShared(Box::new(cls()))));
        assert_eq!(
            t.peel_pointer(),
            Some(&HirType::HeapShared(Box::new(cls())))
        );
    }

    #[test]
    fn test_peel_pointer_declines_a_value() {
        for t in non_class() {
            if matches!(t, HirType::Ptr(_)) {
                continue;
            }
            assert_eq!(t.peel_pointer(), None, "{t:?} is not a pointer");
        }
    }

    // ── peel_array ──────────────────────────────────────────────────────────

    /// **It answers the array, not the element** — the difference from
    /// `peel_indexable`, asserted side by side so neither can drift into the
    /// other.
    #[test]
    fn test_peel_array_answers_the_array_itself() {
        let a = arr(HirType::I32);
        assert_eq!(a.peel_array(), Some(&a));
        assert_eq!(a.peel_indexable(), Some(&HirType::I32));
    }

    #[test]
    fn test_peel_array_sees_through_wrappers() {
        let a = arr(HirType::I32);
        assert_eq!(
            HirType::Nullable(Box::new(a.clone())).peel_array(),
            Some(&a)
        );
        assert_eq!(
            HirType::HeapOwned(Box::new(a.clone())).peel_array(),
            Some(&a)
        );
        assert_eq!(arena(a.clone()).peel_array(), Some(&a));
    }

    #[test]
    fn test_peel_array_declines_what_is_not_an_array() {
        for t in non_class() {
            assert_eq!(t.peel_array(), None, "{t:?} is not an array");
        }
        assert_eq!(cls().peel_array(), None);
    }

    // ── range_elem ──────────────────────────────────────────────────────────

    #[test]
    fn test_range_elem_answers_for_a_range() {
        assert_eq!(
            HirType::Range(Box::new(HirType::I64)).range_elem(),
            Some(&HirType::I64)
        );
    }

    /// Not through a wrapper: a `Range` is the shape a `for … of` iterates, and
    /// a nullable one is not that shape.
    #[test]
    fn test_range_elem_declines_everything_else() {
        for t in non_class() {
            assert_eq!(t.range_elem(), None);
        }
        assert!(
            HirType::Nullable(Box::new(HirType::Range(Box::new(HirType::I64))))
                .range_elem()
                .is_none()
        );
    }

    // ── peel_indexable ──────────────────────────────────────────────────────

    #[test]
    fn test_peel_indexable_answers_the_element_of_an_array() {
        assert_eq!(arr(cls()).peel_indexable(), Some(&cls()));
    }

    #[test]
    fn test_peel_indexable_answers_the_pointee_of_a_pointer() {
        assert_eq!(
            HirType::Ptr(Some(Box::new(HirType::I8))).peel_indexable(),
            Some(&HirType::I8)
        );
    }

    /// An arena reference to an array indexes to the element; one to anything
    /// else indexes to what it holds.
    #[test]
    fn test_peel_indexable_looks_inside_an_arena_reference() {
        assert_eq!(arena(arr(cls())).peel_indexable(), Some(&cls()));
        assert_eq!(arena(HirType::I64).peel_indexable(), Some(&HirType::I64));
    }

    #[test]
    fn test_peel_indexable_sees_through_a_nullable() {
        let t = HirType::Nullable(Box::new(arr(HirType::F32)));
        assert_eq!(t.peel_indexable(), Some(&HirType::F32));
    }

    #[test]
    fn test_peel_indexable_declines_an_opaque_pointer() {
        assert_eq!(HirType::Ptr(None).peel_indexable(), None);
    }

    #[test]
    fn test_peel_indexable_declines_a_scalar() {
        for t in [HirType::I64, HirType::Bool, HirType::Unit, HirType::Error] {
            assert_eq!(t.peel_indexable(), None, "{t:?} is not indexable");
        }
    }

    /// A `string` is not indexable as an array of its element type — indexing a
    /// string is its own lowering, not this peeler's answer.
    #[test]
    fn test_peel_indexable_declines_a_string() {
        assert_eq!(HirType::String.peel_indexable(), None);
    }

    #[test]
    fn test_future_value_reads_one_future_layer_and_nothing_else() {
        let future = HirType::Future(Box::new(HirType::String));
        let nested = HirType::Future(Box::new(future.clone()));
        assert_eq!(future.future_value(), Some(&HirType::String));
        assert_eq!(nested.future_value(), Some(&future));
        let nullable = HirType::Nullable(Box::new(future));
        for other in [HirType::String, HirType::Unit, nullable] {
            assert_eq!(other.future_value(), None, "{other:?}");
        }
    }

    #[test]
    fn test_awaited_value_of_a_direct_result_is_the_type_itself() {
        let future = HirType::Future(Box::new(HirType::I32));
        assert_eq!(future.awaited_value(), &HirType::I32);
        assert_eq!(HirType::I32.awaited_value(), &HirType::I32);
        assert_eq!(HirType::Unit.awaited_value(), &HirType::Unit);
    }

    #[test]
    fn test_peel_class_id_through_future_reads_into_future_and_range() {
        let future = HirType::Future(Box::new(HirType::User(NAMED_CLASS)));
        let owned = HirType::HeapOwned(Box::new(HirType::User(NAMED_CLASS)));
        let range = HirType::Range(Box::new(owned));
        assert_eq!(future.peel_class_id_through_future(), Some(NAMED_CLASS));
        assert_eq!(range.peel_class_id_through_future(), Some(NAMED_CLASS));
        assert_eq!(future.peel_class_id(), None);
    }

    #[test]
    fn test_peel_class_id_through_future_declines_a_primitive() {
        assert_eq!(HirType::I32.peel_class_id_through_future(), None);
    }

    #[test]
    fn test_pointee_class_id_reaches_the_class_through_every_wrapper() {
        let class = TypeId::new(4);
        let user = || Box::new(HirType::User(class));
        let types = [
            HirType::User(class),
            HirType::HeapOwned(user()),
            HirType::HeapShared(user()),
            HirType::HeapWeak(user()),
            HirType::Borrow(user()),
            HirType::Nullable(user()),
            HirType::ArenaRef(user(), crate::ids::ArenaId::new(0)),
            HirType::Ptr(Some(user())),
            HirType::Nullable(Box::new(HirType::Ptr(Some(user())))),
        ];
        for ty in types {
            assert_eq!(ty.pointee_class_id(), Some(class), "{ty:?}");
        }
    }

    #[test]
    fn test_pointee_class_id_stops_at_what_is_not_a_class() {
        let array_of_class = HirType::Array {
            elem: Box::new(HirType::User(TypeId::new(4))),
            size: crate::ty::ArraySize::Dynamic,
        };
        for ty in [HirType::I64, HirType::Ptr(None), array_of_class] {
            assert_eq!(ty.pointee_class_id(), None, "{ty:?}");
        }
    }
}
