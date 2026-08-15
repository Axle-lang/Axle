//! How a receiver and a refcounted pointer cross the ABI.
//!
//! Destined for [`crate::HirFunction`] and the refcount statements; written by
//! the `axle_sema` passes that know the class kind and the pointer's provenance,
//! read by codegen's signature declaration and refcount emission.

use serde::{Deserialize, Serialize};

/// How the `self` receiver appears in a function's LLVM signature.
///
/// The three shapes are genuinely different ABIs — a pointer, an integer
/// registry index, and a parameter the HIR carries but the signature does not —
/// and picking the wrong one is not a pessimisation: a signature whose parameter
/// count disagrees with its call sites fails verification, and one whose
/// parameter *type* disagrees passes verification and reads a pointer out of an
/// integer.
///
/// # Which way "conservative" runs
///
/// There is no conservative answer here, because every variant is a distinct
/// contract rather than a level of knowledge. [`SelfAbiKind::None`] is the
/// default because it is the shape of a free function, which is what a
/// [`crate::HirFunction`] built without a receiver is; the pass that gives a
/// function a receiver states which kind at the same moment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum SelfAbiKind {
    /// No receiver: a free function, or a static method. The default.
    #[default]
    None,
    /// `self` is a pointer to the instance — the ordinary method shape.
    Pointer,
    /// `self` is the receiver itself, passed by value: a primitive `impl Self`
    /// method, whose receiver is an `i64` / `f64` / … rather than an address.
    Value,
    /// `self` is the integer registry index of a stdlib handle-class instance.
    /// The native side takes the integer; there is no pointer anywhere.
    HandleIndex,
    /// The HIR carries a synthetic `self` parameter that the LLVM signature does
    /// **not**: a native handle-class constructor, whose FFI shim allocates the
    /// handle and returns it rather than receiving one. Sema keeps the parameter
    /// so the standard arity rule validates `new C(args)`; codegen strips it.
    SynthesizedNotPassed,
}

impl SelfAbiKind {
    /// How many leading HIR parameters the LLVM signature drops.
    ///
    /// One for [`SelfAbiKind::SynthesizedNotPassed`], zero for every other
    /// shape — including [`SelfAbiKind::None`], which has no receiver to drop.
    pub fn stripped_leading_params(self) -> usize {
        match self {
            SelfAbiKind::SynthesizedNotPassed => 1,
            SelfAbiKind::None
            | SelfAbiKind::Pointer
            | SelfAbiKind::Value
            | SelfAbiKind::HandleIndex => 0,
        }
    }
}

/// What a refcount site knows about the nullity of the pointer it operates on.
///
/// # Which way "conservative" runs
///
/// [`PointerNullability::MaybeNull`] emits the null guard. It protects against
/// dereferencing a null refcount header, and it costs one compare and one branch
/// per increment or decrement. Claiming non-null for a pointer that can be null
/// removes the guard and faults on the first null.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum PointerNullability {
    /// The pointer may be null, so the `ptr != null` guard is emitted. The
    /// default.
    #[default]
    MaybeNull,
    /// The pointer is statically non-null — an owned, shared, borrowed or
    /// arena-referencing value, never a nullable one — so the guard is dead.
    NonNull,
}

impl PointerNullability {
    /// Whether codegen emits the `ptr != null` guard around the operation.
    pub fn emits_null_guard(self) -> bool {
        matches!(self, PointerNullability::MaybeNull)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_self_abi_kind_default_is_no_receiver_and_strips_nothing() {
        let k = SelfAbiKind::default();
        assert_eq!(k, SelfAbiKind::None);
        assert_eq!(k.stripped_leading_params(), 0);
    }

    #[test]
    fn test_self_abi_kind_only_the_synthesized_receiver_is_stripped() {
        // The failure this names: stripping a real receiver leaves the callee
        // reading its first argument as `self`; not stripping the synthetic one
        // makes the declaration disagree with every call site.
        assert_eq!(SelfAbiKind::Pointer.stripped_leading_params(), 0);
        assert_eq!(SelfAbiKind::HandleIndex.stripped_leading_params(), 0);
        assert_eq!(
            SelfAbiKind::SynthesizedNotPassed.stripped_leading_params(),
            1
        );
    }

    #[test]
    fn test_pointer_nullability_default_keeps_the_null_guard() {
        let n = PointerNullability::default();
        assert_eq!(n, PointerNullability::MaybeNull);
        assert!(n.emits_null_guard());
        assert!(!PointerNullability::NonNull.emits_null_guard());
    }

    #[test]
    fn test_abi_facts_round_trip_through_bincode() {
        let cfg = bincode::config::standard();
        for k in [
            SelfAbiKind::None,
            SelfAbiKind::Pointer,
            SelfAbiKind::HandleIndex,
            SelfAbiKind::SynthesizedNotPassed,
        ] {
            let bytes = bincode::serde::encode_to_vec(k, cfg).expect("encode");
            let (back, _): (SelfAbiKind, usize) =
                bincode::serde::decode_from_slice(&bytes, cfg).expect("decode");
            assert_eq!(back, k);
        }
        for n in [PointerNullability::MaybeNull, PointerNullability::NonNull] {
            let bytes = bincode::serde::encode_to_vec(n, cfg).expect("encode");
            let (back, _): (PointerNullability, usize) =
                bincode::serde::decode_from_slice(&bytes, cfg).expect("decode");
            assert_eq!(back, n);
        }
    }
}
