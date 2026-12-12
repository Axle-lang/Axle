//! What a value can be indexed as — the element type `v[i]` reads.
//!
//! Kept apart from the wrapper peelers in `peel`: it is the one peeler that
//! refuses a wrapper (`Shared<T[]>`) rather than seeing through it, and the
//! reason is an address, not a shape.

use crate::ty::HirType;

impl HirType {
    /// Element type of an indexable value: array element, or the
    /// element type behind a pointer wrapper. `Heap<Array<T>>` and
    /// `Heap<T>` both peel to `T` — `new T[count]` produces the
    /// latter, `T[count]` the former, and indexing wants `T` either
    /// way. Peels through `Nullable` wrappers.
    ///
    /// A typed raw pointer `ptr<T>` peels to `T`, the same projection
    /// [`HirType::peel_pointer`] performs for `*p`: `p[i]` is that
    /// deref at a stride, so the two must agree on the pointee or
    /// sema types one of the forms as `Unit` and the shape reaches a
    /// backend that cannot emit it. Opaque `ptr` (`Ptr(None)`) stays
    /// `None` — a flat element GEP has no stride without a pointee.
    ///
    /// A `Shared<T[]>` is **not** indexable: its handle addresses the array
    /// header, not the elements, so an index through it would read the header
    /// as data. Sema reaches the array through a
    /// [`CastKind::SharedArrayPayload`](crate::CastKind::SharedArrayPayload)
    /// view at the few readers that take one; everywhere else the `None` here
    /// is a type error rather than a wrong address.
    pub fn peel_indexable(&self) -> Option<&HirType> {
        match self {
            HirType::Array { elem, .. } => Some(elem),
            HirType::HeapShared(inner) if matches!(**inner, HirType::Array { .. }) => None,
            HirType::Ptr(Some(inner)) => Some(inner),
            HirType::HeapOwned(inner)
            | HirType::HeapShared(inner)
            | HirType::HeapWeak(inner)
            | HirType::Borrow(inner)
            | HirType::ArenaRef(inner, _) => Some(match inner.as_ref() {
                HirType::Array { elem, .. } => elem,
                inner_ty @ (HirType::Bounded { .. }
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
                | HirType::ArenaRef(..)
                | HirType::HeapOwned(_)
                | HirType::HeapShared(_)
                | HirType::HeapWeak(_)
                | HirType::Borrow(_)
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
                | HirType::TypeParam(_)) => inner_ty,
            }),
            HirType::Nullable(inner) => inner.peel_indexable(),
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
            | HirType::Tuple(_)
            | HirType::Function(_)
            | HirType::Future(_)
            | HirType::Range(_)
            | HirType::Vec { .. }
            | HirType::User(_)
            | HirType::TraitObject { .. }
            | HirType::Error
            | HirType::Ptr(None)
            | HirType::TypeParam(_) => None,
        }
    }
}
