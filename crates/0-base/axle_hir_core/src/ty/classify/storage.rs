//! Storage-shape classification of [`HirType`]: arrays, handles, and whether a
//! value fits one SSA register.
//!
//! Entry invariant: a fully-resolved type. Exit invariant: exhaustive matches,
//! so a new variant must be classified before the crate compiles.

use crate::ty::{ArraySize, HirType};

impl HirType {
    /// `true` for an array of either kind — inline `T[N]` or heap `T[]`.
    ///
    /// The two halves are [`is_static_array`](Self::is_static_array) and
    /// [`is_dynamic_array`](Self::is_dynamic_array); ask this one where
    /// the storage does not matter, such as recognising an indexable
    /// operand.
    pub fn is_array(&self) -> bool {
        matches!(self, HirType::Array { .. })
    }

    /// `true` for the `Future<T>` handle. A `Thread` is a concurrency handle
    /// too but is a class, not this wrapper: it is a [`HirType::User`], and the
    /// consumers of this predicate are asking about the wrapper.
    ///
    /// A `Future<T>` is an `i64` in the handle space: copied like a scalar,
    /// consumed once (`await`), and owning nothing the type itself has to
    /// release.
    pub fn is_future_handle(&self) -> bool {
        matches!(self, HirType::Future(_))
    }

    /// `true` for a type a handle travels in as itself: a `Future<T>`, or an
    /// array or a tuple holding one at any depth — the shapes a local of the
    /// frame holds handles in and a consuming verb reads them out of.
    ///
    /// A class field is not looked through: what an object reaches is a question
    /// about the program's type table, not about the type.
    #[allow(clippy::wildcard_enum_match_arm)] // every other type holds its values behind a name of its own
    pub fn carries_future_handle(&self) -> bool {
        match self {
            HirType::Future(_) => true,
            HirType::Array { elem, size: _ } => elem.carries_future_handle(),
            HirType::Tuple(parts) => parts.iter().any(HirType::carries_future_handle),
            _ => false,
        }
    }

    /// `true` for a buffer whose elements are scalars — it carries no pointer to
    /// anything, so what it holds can name no other allocation.
    pub fn is_scalar_buffer(&self) -> bool {
        match self {
            HirType::Array {
                elem,
                size: ArraySize::Dynamic,
            }
            | HirType::HeapOwned(elem) => elem.is_value_primitive(),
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
            | HirType::ArenaRef(..)
            | HirType::HeapShared(_)
            | HirType::HeapWeak(_)
            | HirType::Borrow(_)
            | HirType::Ptr(_)
            | HirType::Array { .. }
            | HirType::Tuple(_)
            | HirType::Function(_)
            | HirType::Future(_)
            | HirType::Nullable(_)
            | HirType::Range(_)
            | HirType::Vec { .. }
            | HirType::User(_)
            | HirType::TraitObject { .. }
            | HirType::TypeParam(_)
            | HirType::Error => false,
        }
    }

    /// `true` for a dynamic array (`T[]`) — a heap buffer with a
    /// runtime length, carrying the `[ capacity | length ]` header.
    /// Distinct from a static `T[N]` (inline, no header). Read where
    /// codegen must single out the header-bearing buffers: the
    /// header-base recovery on `free`, the runtime bounds guard.
    pub fn is_dynamic_array(&self) -> bool {
        match self {
            HirType::Array { size, .. } => {
                matches!(size, ArraySize::Dynamic)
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
            | HirType::String
            | HirType::ArenaRef(..)
            | HirType::HeapOwned(_)
            | HirType::HeapShared(_)
            | HirType::HeapWeak(_)
            | HirType::Borrow(_)
            | HirType::Ptr(_)
            | HirType::Tuple(_)
            | HirType::Function(_)
            | HirType::Future(_)
            | HirType::Nullable(_)
            | HirType::Range(_)
            | HirType::Vec { .. }
            | HirType::User(_)
            | HirType::TraitObject { .. }
            | HirType::TypeParam(_)
            | HirType::Error => false,
        }
    }

    /// `true` for a value struct, an enum or a `T[N]`: a value laid out in the
    /// place that holds it, so a copy of it is another place.
    pub fn is_laid_out_in_its_holder(&self) -> bool {
        matches!(self, HirType::User(_)) || self.is_static_array()
    }

    /// `true` for a static array (`T[N]`) — a fixed-size buffer that
    /// sits inline in its parent storage with no runtime length header.
    /// Twin of [`is_dynamic_array`](Self::is_dynamic_array): read where
    /// codegen must single out the inline buffers that use a typed
    /// `[N x T]` GEP shape and cross the ABI as an opaque pointer (a
    /// static array param), as opposed to the header-bearing dynamic
    /// `T[]`.
    pub fn is_static_array(&self) -> bool {
        match self {
            HirType::Array { size, .. } => {
                matches!(size, ArraySize::Static(_))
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
            | HirType::String
            | HirType::ArenaRef(..)
            | HirType::HeapOwned(_)
            | HirType::HeapShared(_)
            | HirType::HeapWeak(_)
            | HirType::Borrow(_)
            | HirType::Ptr(_)
            | HirType::Tuple(_)
            | HirType::Function(_)
            | HirType::Future(_)
            | HirType::Nullable(_)
            | HirType::Range(_)
            | HirType::Vec { .. }
            | HirType::User(_)
            | HirType::TraitObject { .. }
            | HirType::TypeParam(_)
            | HirType::Error => false,
        }
    }

    /// The compile-time element count of a static array (`T[N]`), or
    /// `None` for a dynamic array / non-array. Lets codegen read the
    /// guard length without re-matching the `Array { Static(n) }` shape.
    pub fn static_array_len(&self) -> Option<u64> {
        // `if let` rather than a `match … { _ => None }`: this crate
        // denies `clippy::wildcard_enum_match_arm`, so a wildcard arm
        // over `HirType` fails the lint. The single-pattern `if let`
        // extracts the `Static(n)` payload without a wildcard.
        if let HirType::Array {
            size: ArraySize::Static(n),
            ..
        } = self
        {
            Some(*n)
        } else {
            None
        }
    }

    /// `true` for HIR types whose runtime representation is a single
    /// SSA value at the LLVM level — scalars (integers, floats, bool,
    /// char, unit), `String`, the pointer-like wrappers
    /// (`HeapOwned<T>`, `HeapShared<T>`, `Borrow<T>`, `ArenaRef<T>`),
    /// and `Nullable<T>`. Aggregate shapes (`Array`, user `struct` /
    /// `class` by value, `Tuple`, `Range`) require an alloca for
    /// addressable storage and do not fit.
    ///
    /// Used by sema's `slot_class` analysis to decide between
    /// `SlotClass::Direct` and `SlotClass::Alloca`.
    pub fn fits_in_ssa_value(&self) -> bool {
        match self {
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
            | HirType::Bounded { .. }
            | HirType::String
            | HirType::HeapOwned(_)
            | HirType::HeapShared(_)
            | HirType::HeapWeak(_)
            | HirType::Borrow(_)
            | HirType::ArenaRef(..)
            | HirType::Nullable(_)
            | HirType::Ptr(_) => true,
            HirType::Array { .. }
            | HirType::Tuple(_)
            | HirType::Function(_)
            | HirType::Future(_)
            | HirType::Range(_)
            | HirType::Vec { .. }
            | HirType::User(_)
            | HirType::TraitObject { .. }
            | HirType::TypeParam(_) => false,
        }
    }

    /// `true` when a value of this type rides the uniform `i64` **handle
    /// slot** the concurrency thunk widens into and `await` narrows back
    /// out of — the round-trip set `spawn` / `await` rest on.
    ///
    /// Single source of truth for that set: sema's `hir_checks::launch_check`
    /// raises E0729 off it and codegen projects it onto its widen / narrow
    /// arms.
    ///
    /// A type admitted here with no codegen arm is a program the gate
    /// cleared and codegen refused with an internal error. Each refused shape
    /// has no defined `i64` transport.
    ///
    /// Not [`fits_in_ssa_value`](Self::fits_in_ssa_value): a `Nullable` fits a
    /// register yet no handle carries it, while an `Array` rides a handle yet
    /// needs an alloca.
    pub fn is_handle_portable(&self) -> bool {
        match self {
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
            | HirType::HeapOwned(_)
            | HirType::HeapShared(_)
            | HirType::HeapWeak(_)
            | HirType::ArenaRef(..)
            | HirType::Borrow(_)
            | HirType::Ptr(_)
            | HirType::Tuple(_)
            | HirType::Array { .. }
            | HirType::User(_)
            | HirType::TraitObject { .. } => true,
            HirType::Vec { .. }
            | HirType::Function(_)
            | HirType::Range(_)
            | HirType::Nullable(_)
            | HirType::Future(_)
            | HirType::TypeParam(_)
            | HirType::Error => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ids::{ArenaId, TypeId};
    use crate::positions::TypeParamIndex;
    use crate::ty::TupleShape;

    const CLASS: TypeId = TypeId::new(3);
    const STATIC_LEN: u64 = 4;
    const ZERO_LEN: u64 = 0;

    fn boxed(ty: HirType) -> Box<HirType> {
        Box::new(ty)
    }

    fn dynamic(elem: HirType) -> HirType {
        HirType::Array {
            elem: boxed(elem),
            size: ArraySize::Dynamic,
        }
    }

    fn fixed(elem: HirType, len: u64) -> HirType {
        HirType::Array {
            elem: boxed(elem),
            size: ArraySize::Static(len),
        }
    }

    #[test]
    fn test_is_array_admits_both_storage_kinds_not_a_wrapper_of_one() {
        assert!(dynamic(HirType::I32).is_array());
        assert!(fixed(HirType::I32, STATIC_LEN).is_array());
        for ty in [
            HirType::Nullable(boxed(dynamic(HirType::I32))),
            HirType::HeapOwned(boxed(dynamic(HirType::I32))),
            HirType::I32,
        ] {
            assert!(!ty.is_array(), "{ty:?} is not itself an array");
        }
    }

    #[test]
    fn test_is_future_handle_only_the_future_wrapper() {
        assert!(HirType::Future(boxed(HirType::I32)).is_future_handle());
        for ty in [
            HirType::User(CLASS),
            HirType::Nullable(boxed(HirType::Future(boxed(HirType::I32)))),
            HirType::I64,
        ] {
            assert!(!ty.is_future_handle(), "{ty:?} is not a future handle");
        }
    }

    #[test]
    fn test_is_scalar_buffer_dynamic_array_and_owned_box_of_scalars() {
        for ty in [
            dynamic(HirType::I32),
            dynamic(HirType::F64),
            dynamic(HirType::Bool),
            dynamic(HirType::Char),
            HirType::HeapOwned(boxed(HirType::I32)),
        ] {
            assert!(ty.is_scalar_buffer(), "{ty:?} holds only scalars");
        }
    }

    /// An element that is itself a pointer, a string or an object can name another
    /// allocation, so the buffer is not a scalar one.
    #[test]
    fn test_is_scalar_buffer_pointer_string_or_object_elements_are_not_scalar() {
        for ty in [
            dynamic(HirType::String),
            dynamic(HirType::User(CLASS)),
            dynamic(HirType::HeapOwned(boxed(HirType::I32))),
            HirType::HeapOwned(boxed(HirType::User(CLASS))),
        ] {
            assert!(!ty.is_scalar_buffer(), "{ty:?} can name another allocation");
        }
    }

    #[test]
    fn test_is_scalar_buffer_non_buffer_shapes_are_false() {
        for ty in [
            HirType::I32,
            HirType::String,
            HirType::Ptr(None),
            HirType::Borrow(boxed(HirType::I32)),
        ] {
            assert!(!ty.is_scalar_buffer(), "{ty:?} is not a scalar buffer");
        }
    }

    #[test]
    fn test_is_dynamic_array_only_for_dynamic_size() {
        assert!(dynamic(HirType::I32).is_dynamic_array());
        for ty in [
            fixed(HirType::I32, STATIC_LEN),
            HirType::I32,
            HirType::Nullable(boxed(dynamic(HirType::I32))),
            HirType::Tuple(Vec::new().into()),
        ] {
            assert!(!ty.is_dynamic_array(), "{ty:?} is not a dynamic array");
        }
    }

    #[test]
    fn test_is_static_array_only_for_static_size() {
        assert!(fixed(HirType::I32, STATIC_LEN).is_static_array());
        for ty in [
            dynamic(HirType::I32),
            HirType::String,
            HirType::Nullable(boxed(fixed(HirType::I32, STATIC_LEN))),
        ] {
            assert!(!ty.is_static_array(), "{ty:?} is not a static array");
        }
    }

    /// A zero-length static array is still a static array, so its length is
    /// `Some(0)` rather than the `None` a non-array answers.
    #[test]
    fn test_static_array_len_reports_the_declared_count_including_zero() {
        assert_eq!(
            fixed(HirType::I32, STATIC_LEN).static_array_len(),
            Some(STATIC_LEN)
        );
        assert_eq!(
            fixed(HirType::I32, ZERO_LEN).static_array_len(),
            Some(ZERO_LEN)
        );
    }

    #[test]
    fn test_static_array_len_none_for_dynamic_and_non_arrays() {
        assert_eq!(dynamic(HirType::I32).static_array_len(), None);
        assert_eq!(HirType::I32.static_array_len(), None);
        assert_eq!(
            HirType::Nullable(boxed(fixed(HirType::I32, STATIC_LEN))).static_array_len(),
            None
        );
        assert_eq!(
            HirType::HeapOwned(boxed(fixed(HirType::I32, STATIC_LEN))).static_array_len(),
            None
        );
    }

    #[test]
    fn test_fits_in_ssa_value_scalars_pointer_wrappers_and_nullable_fit() {
        for ty in [
            HirType::I8,
            HirType::U64,
            HirType::F64,
            HirType::Bool,
            HirType::Char,
            HirType::Unit,
            HirType::Error,
            HirType::String,
            HirType::HeapOwned(boxed(HirType::I32)),
            HirType::HeapShared(boxed(HirType::I32)),
            HirType::HeapWeak(boxed(HirType::I32)),
            HirType::Borrow(boxed(HirType::I32)),
            HirType::ArenaRef(boxed(HirType::I32), ArenaId::new(0)),
            HirType::Nullable(boxed(HirType::I32)),
            HirType::Ptr(None),
        ] {
            assert!(ty.fits_in_ssa_value(), "{ty:?} is one SSA value");
        }
    }

    #[test]
    fn test_fits_in_ssa_value_aggregates_handles_and_user_types_need_an_alloca() {
        for ty in [
            fixed(HirType::I32, STATIC_LEN),
            dynamic(HirType::I32),
            HirType::Tuple(vec![HirType::I32].into()),
            HirType::Future(boxed(HirType::I32)),
            HirType::Range(boxed(HirType::I32)),
            HirType::Vec {
                elem: boxed(HirType::I32),
                lanes: 4,
            },
            HirType::User(CLASS),
            HirType::TraitObject {
                trait_id: CLASS,
                args: Vec::new(),
            },
            HirType::TypeParam(TypeParamIndex::new(0)),
        ] {
            assert!(!ty.fits_in_ssa_value(), "{ty:?} needs addressable storage");
        }
    }

    /// The two predicates answer differently on purpose: a nullable fits a register
    /// but no handle carries it, and a dynamic array rides a handle yet needs memory.
    #[test]
    fn test_fits_in_ssa_value_and_handle_portable_disagree_on_nullable_and_array() {
        let nullable = HirType::Nullable(boxed(HirType::I32));
        assert!(nullable.fits_in_ssa_value());
        assert!(!nullable.is_handle_portable());

        let array = dynamic(HirType::I32);
        assert!(!array.fits_in_ssa_value());
        assert!(array.is_handle_portable());
    }

    #[test]
    fn test_carries_future_handle_looks_through_arrays_and_tuples_only() {
        let future = || HirType::Future(boxed(HirType::I32));
        let nested = dynamic(HirType::Tuple(TupleShape::unlabelled(vec![
            HirType::I32,
            dynamic(future()),
        ])));
        for ty in [future(), dynamic(future()), nested] {
            assert!(ty.carries_future_handle(), "{ty:?}");
        }

        let boxed_handle = HirType::Nullable(boxed(future()));
        for ty in [HirType::User(CLASS), dynamic(HirType::I32), boxed_handle] {
            assert!(!ty.carries_future_handle(), "{ty:?}");
        }
    }
}

#[cfg(test)]
#[path = "storage_tests.rs"]
mod storage_tests;
