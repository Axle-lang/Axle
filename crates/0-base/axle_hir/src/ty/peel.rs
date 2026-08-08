//! Wrapper-peeling helpers on [`HirType`].
//!
//! All four methods preserve the exhaustive-match discipline (no `_`
//! arm) so adding a new `HirType` variant forces a compile-time
//! decision per peeler.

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
}
