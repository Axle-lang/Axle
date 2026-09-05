//! Wrapper-peeling helpers on [`HirType`].
//!
//! All four methods preserve the exhaustive-match discipline (no `_`
//! arm) so adding a new `HirType` variant forces a compile-time
//! decision per peeler.

use std::collections::HashSet;

use super::HirType;
use crate::TypeId;

impl HirType {
    /// Peel pointer / nullable / arena wrappers down to the underlying
    /// class id, if any. Returns `None` for primitives, tuples, arrays,
    /// function types, … — surfaces a "this isn't a class shape" without
    /// the caller doing the match itself.
    pub fn peel_class_id(&self) -> Option<TypeId> {
        match self {
            HirType::User(id) => Some(*id),
            HirType::HeapOwned(inner)
            | HirType::HeapShared(inner)
            | HirType::HeapWeak(inner)
            | HirType::Borrow(inner)
            | HirType::Nullable(inner) => inner.peel_class_id(),
            HirType::ArenaRef(inner, _) => inner.peel_class_id(),
            HirType::I8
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
            | HirType::Task(_)
            | HirType::Future(_)
            | HirType::Range(_)
            | HirType::Vec { .. }
            | HirType::Ptr(_)
            | HirType::TypeParam(_) => None,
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
            | HirType::HeapOwned(_)
            | HirType::HeapShared(_)
            | HirType::HeapWeak(_)
            | HirType::Borrow(_)
            | HirType::ArenaRef(_, _)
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
            | HirType::Task(_)
            | HirType::Future(_)
            | HirType::Range(_)
            | HirType::Vec { .. }
            | HirType::Ptr(_)
            | HirType::TypeParam(_) => self,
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
            HirType::User(id) => Some(*id),
            HirType::HeapOwned(inner)
            | HirType::HeapShared(inner)
            | HirType::HeapWeak(inner)
            | HirType::Borrow(inner)
            | HirType::Nullable(inner) => inner.peel_class_id_through_array(),
            HirType::ArenaRef(inner, _) => inner.peel_class_id_through_array(),
            HirType::Array { elem, .. } => elem.peel_class_id_through_array(),
            HirType::I8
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
            | HirType::Task(_)
            | HirType::Future(_)
            | HirType::Range(_)
            | HirType::Vec { .. }
            | HirType::Ptr(_)
            | HirType::TypeParam(_) => None,
        }
    }

    /// The result type carried by a concurrency handle: `Some(&T)` for
    /// `Task<T>` (thread world) and `Future<T>` (async world), `None`
    /// for any other type. Single accessor for the "unwrap a handle's
    /// inner" model operation the spawn / await / segmenter paths share,
    /// so a third concurrency world would extend one match, not several.
    pub fn handle_inner(&self) -> Option<&HirType> {
        match self {
            HirType::Task(inner) | HirType::Future(inner) => Some(inner),
            HirType::I8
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
            | HirType::ArenaRef(..)
            | HirType::HeapOwned(_)
            | HirType::HeapShared(_)
            | HirType::HeapWeak(_)
            | HirType::Borrow(_)
            | HirType::Ptr(_)
            | HirType::Array { .. }
            | HirType::Tuple(_)
            | HirType::Function(_)
            | HirType::Nullable(_)
            | HirType::Range(_)
            | HirType::Vec { .. }
            | HirType::User(_)
            | HirType::TypeParam(_)
            | HirType::Error => None,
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
            HirType::User(_) => HirType::User(id),
            HirType::HeapOwned(inner) => HirType::HeapOwned(Box::new(inner.with_class_id(id))),
            HirType::HeapShared(inner) => HirType::HeapShared(Box::new(inner.with_class_id(id))),
            HirType::HeapWeak(inner) => HirType::HeapWeak(Box::new(inner.with_class_id(id))),
            HirType::Borrow(inner) => HirType::Borrow(Box::new(inner.with_class_id(id))),
            HirType::Nullable(inner) => HirType::Nullable(Box::new(inner.with_class_id(id))),
            HirType::ArenaRef(inner, arena) => {
                HirType::ArenaRef(Box::new(inner.with_class_id(id)), *arena)
            }
            HirType::I8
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
            | HirType::Task(_)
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
            HirType::I8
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
            | HirType::Task(_)
            | HirType::Future(_)
            | HirType::Nullable(_)
            | HirType::Range(_)
            | HirType::Vec { .. }
            | HirType::User(_)
            | HirType::Error
            | HirType::Ptr(_)
            | HirType::TypeParam(_) => self,
        }
    }

    /// Strip exactly one pointer wrapper (`HeapOwned` / `HeapShared`
    /// / `Borrow` / `ArenaRef`). Returns `None` for non-pointer
    /// types — including `Nullable`, which is a value-level option
    /// rather than a memory wrapper.
    pub fn peel_pointer(&self) -> Option<&HirType> {
        match self {
            HirType::HeapOwned(inner)
            | HirType::HeapShared(inner)
            | HirType::HeapWeak(inner)
            | HirType::Borrow(inner)
            | HirType::ArenaRef(inner, _) => Some(inner),
            // Typed raw pointer (`ptr<T>`) — deref/store both project
            // through the element type. Opaque `ptr` (`Ptr(None)`) has
            // no pointee, callers handle it with the standard
            // "needs a cast" diagnostic.
            HirType::Ptr(Some(inner)) => Some(inner),
            HirType::I8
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
            | HirType::Task(_)
            | HirType::Future(_)
            | HirType::Nullable(_)
            | HirType::Range(_)
            | HirType::Vec { .. }
            | HirType::User(_)
            | HirType::Error
            | HirType::Ptr(None)
            | HirType::TypeParam(_) => None,
        }
    }

    /// Peel through pointer / `Nullable` wrappers and return the
    /// innermost `Array { elem, size }` variant itself (not the
    /// element type — call [`HirType::peel_indexable`] for that, or
    /// pattern-match the returned `&HirType::Array { .. }` to read
    /// `size`). Buffer pointer wrappers (`HeapOwned<Array<T>>`,
    /// `Borrow<Array<T>>`, …) are transparent.
    pub fn peel_array(&self) -> Option<&HirType> {
        match self {
            HirType::Array { .. } => Some(self),
            HirType::HeapOwned(inner)
            | HirType::HeapShared(inner)
            | HirType::HeapWeak(inner)
            | HirType::Borrow(inner)
            | HirType::Nullable(inner) => inner.peel_array(),
            HirType::ArenaRef(inner, _) => inner.peel_array(),
            HirType::I8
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
            | HirType::Tuple(_)
            | HirType::Function(_)
            | HirType::Task(_)
            | HirType::Future(_)
            | HirType::Range(_)
            | HirType::Vec { .. }
            | HirType::User(_)
            | HirType::Error
            | HirType::Ptr(_)
            | HirType::TypeParam(_) => None,
        }
    }

    /// Element type of a `Range(elem)` value, else `None`. A range
    /// type is never behind a pointer wrapper (sema stamps `expr.ty`
    /// as a bare `Range(elem)` on a `RangeBinary`), so this is a
    /// direct read rather than a peeler. Lets codegen write
    /// `expr.ty.range_elem().ok_or(...)` instead of an inline
    /// `match &expr.ty` in the expression dispatcher.
    pub fn range_elem(&self) -> Option<&HirType> {
        if let HirType::Range(elem) = self {
            Some(elem)
        } else {
            None
        }
    }

    /// Element type of an indexable value: array element, or the
    /// element type behind a pointer wrapper. `Heap<Array<T>>` and
    /// `Heap<T>` both peel to `T` — `malloc<T>(count)` produces the
    /// latter, `T[count]` the former, and indexing wants `T` either
    /// way. Peels through `Nullable` wrappers.
    ///
    /// A typed raw pointer `ptr<T>` peels to `T`, the same projection
    /// [`HirType::peel_pointer`] performs for `*p`: `p[i]` is that
    /// deref at a stride, so the two must agree on the pointee or
    /// sema types one of the forms as `Unit` and the shape reaches a
    /// backend that cannot emit it. Opaque `ptr` (`Ptr(None)`) stays
    /// `None` — a flat element GEP has no stride without a pointee.
    pub fn peel_indexable(&self) -> Option<&HirType> {
        match self {
            HirType::Array { elem, .. } => Some(elem),
            HirType::Ptr(Some(inner)) => Some(inner),
            HirType::HeapOwned(inner)
            | HirType::HeapShared(inner)
            | HirType::HeapWeak(inner)
            | HirType::Borrow(inner)
            | HirType::ArenaRef(inner, _) => Some(match inner.as_ref() {
                HirType::Array { elem, .. } => elem,
                inner_ty @ (HirType::I8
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
                | HirType::ArenaRef(..)
                | HirType::HeapOwned(_)
                | HirType::HeapShared(_)
                | HirType::HeapWeak(_)
                | HirType::Borrow(_)
                | HirType::Tuple(_)
                | HirType::Function(_)
                | HirType::Task(_)
                | HirType::Future(_)
                | HirType::Nullable(_)
                | HirType::Range(_)
                | HirType::Vec { .. }
                | HirType::User(_)
                | HirType::Error
                | HirType::Ptr(_)
                | HirType::TypeParam(_)) => inner_ty,
            }),
            HirType::Nullable(inner) => inner.peel_indexable(),
            HirType::I8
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
            | HirType::Tuple(_)
            | HirType::Function(_)
            | HirType::Task(_)
            | HirType::Future(_)
            | HirType::Range(_)
            | HirType::Vec { .. }
            | HirType::User(_)
            | HirType::Error
            | HirType::Ptr(None)
            | HirType::TypeParam(_) => None,
        }
    }

    /// Every class id this type names, at any depth — including through the
    /// composite shapes the other peelers stop at.
    ///
    /// The other four answer *what is this type*, and stop as soon as that is
    /// settled: a `Tuple`, a `Function` signature or a `ptr<T>` is not a class
    /// shape, so they return `None` and never look inside. This one answers a
    /// different question — *does this type give somebody a route to an
    /// instance of that class* — and for that every position counts. A native
    /// whose parameter is `ptr<Box>` reaches a `Box` exactly as one whose
    /// parameter is `Box`.
    ///
    /// Exhaustive like its siblings: a new variant carrying a type must be
    /// classified here, because the caller's failure direction is to miss a
    /// route and keep a fact that route invalidates.
    pub fn collect_class_ids(&self, out: &mut HashSet<TypeId>) {
        match self {
            HirType::User(id) => {
                out.insert(*id);
            }
            HirType::HeapOwned(inner)
            | HirType::HeapShared(inner)
            | HirType::HeapWeak(inner)
            | HirType::Borrow(inner)
            | HirType::Nullable(inner)
            | HirType::Task(inner)
            | HirType::Future(inner)
            | HirType::Range(inner)
            | HirType::ArenaRef(inner, _)
            | HirType::Array { elem: inner, .. }
            | HirType::Vec { elem: inner, .. } => inner.collect_class_ids(out),
            HirType::Ptr(inner) => {
                if let Some(inner) = inner {
                    inner.collect_class_ids(out);
                }
            }
            HirType::Tuple(shape) => {
                for e in &shape.elems {
                    e.collect_class_ids(out);
                }
            }
            HirType::Function(sig) => {
                for p in &sig.params {
                    p.collect_class_ids(out);
                }
                sig.return_type.collect_class_ids(out);
            }
            HirType::I8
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
            | HirType::TypeParam(_) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ArenaId, ArraySize};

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
            HirType::TypeParam(0),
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

    // ── handle_inner ────────────────────────────────────────────────────────

    #[test]
    fn test_handle_inner_answers_for_a_task_and_a_future() {
        assert_eq!(
            HirType::Task(Box::new(HirType::I32)).handle_inner(),
            Some(&HirType::I32)
        );
        assert_eq!(
            HirType::Future(Box::new(HirType::I32)).handle_inner(),
            Some(&HirType::I32)
        );
    }

    #[test]
    fn test_handle_inner_declines_everything_that_is_not_a_handle() {
        for t in non_class() {
            assert!(t.handle_inner().is_none(), "{t:?} is not a handle");
        }
        assert!(cls().handle_inner().is_none());
        assert!(
            HirType::Nullable(Box::new(HirType::Task(Box::new(HirType::I32))))
                .handle_inner()
                .is_none()
        );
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
}
