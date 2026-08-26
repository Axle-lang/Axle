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
/// Stamped on the `RefcountInc` / `RefcountDec` node by sema and transcribed by
/// codegen (CONV-001). It is a node field rather than a type read at emit time
/// because **the type does not know**: a `Shared<T>` field is typed non-nullable
/// and is still zero — hence null — whenever its constructor leaves it unwritten
/// and [`super::ZeroInitPolicy::Required`] zeroed the instance. Deriving the
/// answer from `HirType` at the emit site drops the guard on exactly that field
/// and faults at teardown.
///
/// # Which way "conservative" runs
///
/// [`PointerNullability::MaybeNull`] emits the null guard. It protects against
/// dereferencing a null refcount header, and it costs one compare and one branch
/// per increment or decrement. Claiming non-null for a pointer that can be null
/// removes the guard and faults on the first null — so it is the default, and a
/// site claims [`PointerNullability::NonNull`] only from a value it holds
/// directly.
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

    /// The verdict for a pointer whose provenance the caller already knows to be
    /// direct — a value it holds, not one it reads out of a container. Only the
    /// type's own nullability is left to ask.
    ///
    /// A caller lowering an `HirExpr` operand wants [`Self::of_operand`]
    /// instead: this one cannot see the field read that makes a non-nullable
    /// type hold a null.
    pub fn of_direct_type(ty: &crate::HirType) -> Self {
        if ty.is_nonnull_pointer() {
            PointerNullability::NonNull
        } else {
            PointerNullability::MaybeNull
        }
    }

    /// The verdict for a refcount operand, from the value the operand is.
    ///
    /// Two questions, and the second is the one a type cannot answer:
    ///
    /// * **is the type nullable** — `Nullable<Shared<T>>`, the `Weak::upgrade`
    ///   result, is null whenever the upgrade failed;
    /// * **does the value come out of a container** — a field or an element.
    ///   `zero_init` zeroes an instance whose constructor does not write every
    ///   field, and `zero_data` zeroes a buffer's capacity, so such a slot holds
    ///   a null the non-nullable element type denies. The array teardown walk
    ///   already guards on exactly this reading; this is the same rule, asked
    ///   once, for every refcount site.
    ///
    /// Tightening the second half to "only when the declaring class is
    /// [`super::ZeroInitPolicy::Required`]" is sound but not available here:
    /// that policy is stamped by an analysis that runs *after* the passes which
    /// build these nodes.
    pub fn of_operand(operand: &crate::HirExpr) -> Self {
        if reads_out_of_a_container(operand) {
            PointerNullability::MaybeNull
        } else {
            Self::of_direct_type(&operand.ty)
        }
    }
}

/// Whether `e` reads its value out of a slot some container owns, rather than
/// holding it directly.
///
/// Enumerated with no wildcard, and that is the point: this predicate is what
/// keeps a null guard on a refcount operand, so a new projection variant must
/// break the build rather than fall to the `false` arm and silently take the
/// guard away. A slot is written by a memset before it is written by the
/// program (`zero_init`, `zero_data`), which is exactly how a non-nullable type
/// comes to hold a null; a value a frame holds directly never passes through
/// one.
fn reads_out_of_a_container(e: &crate::HirExpr) -> bool {
    use crate::HirExprKind as K;
    match &e.kind {
        // The projections. `Deref` and `TupleAccess` read a slot as much as a
        // field does — a raw pointer into zeroed storage, a tuple element the
        // literal left to the memset.
        K::Field(_) | K::SafeField(_) | K::Index(_) | K::TupleAccess { .. } | K::Deref(_) => true,
        // A cast changes how the value is read, never where it is read from.
        K::Cast(c) => reads_out_of_a_container(&c.expr),
        // Everything else is a value this frame holds, produces, or names: a
        // literal, a binding, an allocation, an operator result, a call result,
        // a refcount transition. None of them passes through a slot a memset
        // could have zeroed first.
        K::IntLiteral(_)
        | K::FloatLiteral(_)
        | K::BoolLiteral(_)
        | K::CharLiteral(_)
        | K::StringLiteral(_)
        | K::NullLiteral
        | K::Local(_)
        | K::Param(_)
        | K::Global(_)
        | K::ArrayLen(_)
        | K::ScopedPath { .. }
        | K::EnumCtor { .. }
        | K::SelfExpr
        | K::ArithBinary(_)
        | K::CmpBinary(_)
        | K::LogicBinary(_)
        | K::BitBinary(_)
        | K::RangeBinary(_)
        | K::StringConcat { .. }
        | K::Unary(_)
        | K::Call(_)
        | K::StackAlloc(_)
        | K::ArenaAlloc(_)
        | K::HeapAlloc(_)
        | K::SharedAlloc(_)
        | K::MallocArray(_)
        | K::StructInit(_)
        | K::ArrayInit(_)
        | K::HeapArrayInit { .. }
        | K::ArrayRepeat { .. }
        | K::ArrayConcat { .. }
        | K::TupleInit(_)
        | K::Block(_)
        | K::Ternary(_)
        | K::Match(_)
        | K::MatchType(_)
        | K::NullCoalesce(_)
        | K::Assign(_)
        | K::Compound(_)
        | K::IncDec(_)
        | K::AddrOf(_)
        | K::RefcountInc { .. }
        | K::RefcountDec { .. }
        | K::ShareOwned(_)
        | K::TryUnwrapShared(_)
        | K::Downgrade(_)
        | K::UpgradeWeak(_)
        | K::WeakDec(_)
        | K::LayoutQuery(_)
        | K::TypeCheck(_)
        | K::Spawn(_)
        | K::AsyncBlock(_)
        | K::Await(_)
        | K::TaskIsAlive(_)
        | K::FutureIsDone(_)
        | K::AwaitTimeout(_)
        | K::CoroCreate(_)
        | K::JoinCreate(_)
        | K::Lambda(_)
        | K::FnValue(_)
        | K::Closure(_)
        | K::EnvCapture(_)
        | K::Prefetch(_)
        | K::Error => false,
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
