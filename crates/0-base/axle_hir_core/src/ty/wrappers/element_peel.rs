//! Element peelers on [`HirType`]: what a pointer points at, what an array
//! holds, and what a range or an iterable yields.
//!
//! Split from the wrapper peelers in `peel`, with the same discipline: every
//! match names every variant, so a new `HirType` forces a decision here.

use crate::ty::HirType;

impl HirType {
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

    /// The type a `for … of` variable over a value of this type binds at.
    ///
    /// A `Range<T>` yields its bound type; everything else answers through
    /// [`Self::peel_indexable`], the projection that types `arr[i]`, so
    /// `for (v of arr)` binds `v` to exactly what `arr[i]` reads. A value with
    /// no element answers `Error`: the loop's own check refuses it, and an
    /// element typed `unit` would first raise an unrelated diagnostic at every
    /// use of the variable in the body.
    pub fn iteration_element(&self) -> HirType {
        if let Some(elem) = self.range_elem() {
            return elem.clone();
        }
        self.peel_indexable().cloned().unwrap_or(HirType::Error)
    }
}
