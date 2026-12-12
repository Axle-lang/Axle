//! How a refcounted pointer crosses the ABI: whether it may be null.
//!
//! Destined for the refcount statements, the bindings and the signature;
//! written by the `axle_sema` passes that know the pointer's provenance, read
//! by codegen's refcount emission and signature declaration.

use serde::{Deserialize, Serialize};

use crate::ty::HirType;

/// What a refcount site knows about the nullity of the pointer it operates on.
///
/// Stamped on the `RefcountInc` / `RefcountDec` node by sema and transcribed by
/// codegen (CONV-001).
///
/// It is a node field rather than a type read at emit time because **the type
/// does not know**: a `Shared<T>` field is typed non-nullable and is still zero
/// — hence null — whenever its constructor leaves it unwritten and the
/// pre-constructor `memset` zeroed the instance. Deriving the answer from
/// `HirType` at the emit site drops the guard on exactly that field and faults
/// at teardown.
///
/// # Which way "conservative" runs
///
/// [`PointerNullability::MaybeNull`] emits the null guard. It protects against
/// dereferencing a null refcount header, and it costs one compare and one
/// branch per increment or decrement.
///
/// Claiming non-null for a pointer that can be null removes the guard and
/// faults on the first null — so it is the default, and a site claims
/// [`PointerNullability::NonNull`] only from a value it holds directly.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum PointerNullability {
    /// The pointer may be null, so the `ptr != null` guard is emitted. The
    /// default.
    #[default]
    MaybeNull,
    /// The pointer is statically non-null — an owned, shared, borrowed or
    /// arena-referencing value, held directly rather than read out of a
    /// container — so the guard is dead.
    NonNull,
}

impl PointerNullability {
    /// Whether codegen emits the `ptr != null` guard around the operation.
    pub fn emits_null_guard(self) -> bool {
        matches!(self, PointerNullability::MaybeNull)
    }

    /// Whether a value of type `ty`, proven `self`, may be declared `nonnull`
    /// across a function boundary — a parameter or a return.
    ///
    /// A pointer type is non-null by construction except `Shared<T>`, which a
    /// zeroed `new Shared<T>[n]` slot hands out as a null: that one needs
    /// the proof. A wrong `nonnull` lets LLVM fold the refcount null guards the
    /// value's own operations keep, so the default runs towards withholding it.
    pub fn admits_nonnull_attr(self, ty: &HirType) -> bool {
        ty.is_nonnull_pointer()
            && (self == PointerNullability::NonNull || !ty.is_strong_refcounted())
    }

    /// The verdict for a pointer whose provenance the caller already knows to be
    /// direct — a value it holds, not one it reads out of a container. Only the
    /// type's own nullability is left to ask.
    ///
    /// A caller holding the operand expression asks the expression instead
    /// (its `operand_nullability`): this one cannot see the field read that
    /// makes a non-nullable type hold a null.
    pub fn of_direct_type(ty: &HirType) -> Self {
        Self::when_proven(ty.is_nonnull_pointer())
    }

    /// `NonNull` when a proof that the pointer is non-null holds, `MaybeNull`
    /// otherwise: the stamp a pass writes from its verdict.
    pub fn when_proven(proven: bool) -> Self {
        match proven {
            true => PointerNullability::NonNull,
            false => PointerNullability::MaybeNull,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_pointer_nullability_default_keeps_the_null_guard() {
        let n = PointerNullability::default();
        assert_eq!(n, PointerNullability::MaybeNull);
        assert!(n.emits_null_guard());
        assert!(!PointerNullability::NonNull.emits_null_guard());
    }

    #[test]
    fn test_pointer_nullability_round_trips_through_bincode() {
        let cfg = bincode::config::standard();
        for nullability in [PointerNullability::MaybeNull, PointerNullability::NonNull] {
            let bytes = bincode::serde::encode_to_vec(nullability, cfg).expect("encode");
            let (back, _): (PointerNullability, usize) =
                bincode::serde::decode_from_slice(&bytes, cfg).expect("decode");
            assert_eq!(back, nullability);
        }
    }
}
