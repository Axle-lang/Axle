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
/// contract rather than a level of knowledge.
///
/// [`SelfAbiKind::None`] is the default because it is the shape of a free
/// function, which is what a [`crate::HirFunction`] built without a receiver
/// is; the pass that gives a function a receiver states which kind at the same
/// moment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum SelfAbiKind {
    /// No receiver: a free function, or a static method. The default.
    #[default]
    None,
    /// `self` is a pointer to the instance — the ordinary method shape.
    Pointer,
    /// `self` is the receiver itself, passed by value: a primitive impl-block
    /// method, whose receiver is an `i64` / `f64` / … rather than an address.
    Value,
    /// `self` is the integer registry index of a stdlib handle-class instance.
    /// The native side takes the integer; there is no pointer anywhere.
    HandleIndex,
    /// The HIR carries a synthetic `self` parameter that the LLVM signature
    /// does **not**: a native handle-class constructor, whose FFI shim
    /// allocates the handle and returns it rather than receiving one.
    ///
    /// Sema keeps the parameter so the standard arity rule validates `new
    /// C(args)`; codegen strips it.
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
    pub fn admits_nonnull_attr(self, ty: &crate::HirType) -> bool {
        ty.is_nonnull_pointer()
            && (self == PointerNullability::NonNull || !ty.is_strong_refcounted())
    }

    /// The verdict for a pointer whose provenance the caller already knows to be
    /// direct — a value it holds, not one it reads out of a container. Only the
    /// type's own nullability is left to ask.
    ///
    /// A caller lowering an `HirExpr` operand wants [`Self::of_operand`]
    /// instead: this one cannot see the field read that makes a non-nullable
    /// type hold a null.
    pub fn of_direct_type(ty: &crate::HirType) -> Self {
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

    /// The verdict for a refcount operand, from the value the operand is.
    ///
    /// Two questions, and the second is the one a type cannot answer:
    ///
    /// * **is the type nullable** — `Nullable<Shared<T>>`, the `upgrade`
    ///   result, is null whenever the upgrade failed;
    /// * **does the value come out of a container** — a field or an element.
    ///   `zero_init` zeroes an instance whose constructor does not write every
    ///   field, and `DataInit::Zeroed` clears a buffer's capacity, so such a slot holds
    ///   a null the non-nullable element type denies. The array teardown walk
    ///   already guards on exactly this reading; this is the same rule, asked
    ///   once, for every refcount site.
    ///
    /// Tightening the second half to "only when the declaring class was proved
    /// not to need the pre-constructor `memset`" is sound but not available
    /// here: that proof is stamped by an analysis that runs *after* the passes
    /// which build these nodes.
    pub fn of_operand(operand: &crate::HirExpr) -> Self {
        if reads_out_of_a_container(operand) {
            PointerNullability::MaybeNull
        } else {
            Self::of_direct_type(&operand.ty)
        }
    }

    /// [`Self::of_operand`], but a local answers with its own
    /// [`crate::HirLocal::nullability`] (via `local`), since a local bound from
    /// a zeroed slot holds a null its type denies. `Cast` is peeled first, or an
    /// upcast would be proven non-null from the cast's type alone. An unknown
    /// local and a bare `Param` (its argument may be such a slot read) answer
    /// `MaybeNull`: a guard too many, never a fault.
    pub fn of_operand_with(
        operand: &crate::HirExpr,
        local: impl Fn(crate::LocalId) -> Option<Self>,
    ) -> Self {
        Self::of_binding_operand(operand, local, |_| None)
    }

    /// [`Self::of_operand_with`], where a parameter also answers with its own
    /// [`crate::HirParameter::nullability`] (via `param`) — `NonNull` when every
    /// call site proved its argument.
    pub fn of_binding_operand(
        operand: &crate::HirExpr,
        local: impl Fn(crate::LocalId) -> Option<Self>,
        param: impl Fn(crate::ParamId) -> Option<Self>,
    ) -> Self {
        let mut peeled = operand;
        while let crate::HirExprKind::Cast(c) = &peeled.kind {
            peeled = &*c.expr;
        }
        match &peeled.kind {
            crate::HirExprKind::Local(id) => match local(*id) {
                Some(PointerNullability::NonNull) => Self::of_direct_type(&operand.ty),
                Some(PointerNullability::MaybeNull) | None => PointerNullability::MaybeNull,
            },
            crate::HirExprKind::Param(id) => match param(*id) {
                Some(PointerNullability::NonNull) => Self::of_direct_type(&operand.ty),
                Some(PointerNullability::MaybeNull) | None => PointerNullability::MaybeNull,
            },
            crate::HirExprKind::IntLiteral(_)
            | crate::HirExprKind::FloatLiteral(_)
            | crate::HirExprKind::BoolLiteral(_)
            | crate::HirExprKind::CharLiteral(_)
            | crate::HirExprKind::StringLiteral(_)
            | crate::HirExprKind::NullLiteral
            | crate::HirExprKind::Global(_)
            | crate::HirExprKind::Field(_)
            | crate::HirExprKind::SafeField(_)
            | crate::HirExprKind::Index(_)
            | crate::HirExprKind::ArrayLen(_)
            | crate::HirExprKind::ScopedPath { .. }
            | crate::HirExprKind::EnumCtor { .. }
            | crate::HirExprKind::SelfExpr
            | crate::HirExprKind::ArithBinary(_)
            | crate::HirExprKind::CmpBinary(_)
            | crate::HirExprKind::LogicBinary(_)
            | crate::HirExprKind::BitBinary(_)
            | crate::HirExprKind::RangeBinary(_)
            | crate::HirExprKind::StringConcat { .. }
            | crate::HirExprKind::Unary(_)
            | crate::HirExprKind::Call(_)
            | crate::HirExprKind::StackAlloc(_)
            | crate::HirExprKind::ArenaAlloc(_)
            | crate::HirExprKind::HeapAlloc(_)
            | crate::HirExprKind::SharedAlloc(_)
            | crate::HirExprKind::NewArray(_)
            | crate::HirExprKind::StructInit(_)
            | crate::HirExprKind::ArrayInit(_)
            | crate::HirExprKind::HeapArrayInit { .. }
            | crate::HirExprKind::ArrayRepeat { .. }
            | crate::HirExprKind::ArrayConcat { .. }
            | crate::HirExprKind::TupleInit(_)
            | crate::HirExprKind::TupleAccess { .. }
            | crate::HirExprKind::Block(_)
            | crate::HirExprKind::Ternary(_)
            | crate::HirExprKind::Match(_)
            | crate::HirExprKind::MatchType(_)
            | crate::HirExprKind::NullCoalesce(_)
            | crate::HirExprKind::Assign(_)
            | crate::HirExprKind::Compound(_)
            | crate::HirExprKind::IncDec(_)
            | crate::HirExprKind::Deref(_)
            | crate::HirExprKind::AddrOf(_)
            | crate::HirExprKind::RefcountInc { .. }
            | crate::HirExprKind::RefcountDec { .. }
            | crate::HirExprKind::ShareOwned(_)
            | crate::HirExprKind::TryUnwrapShared(_)
            | crate::HirExprKind::Downgrade(_)
            | crate::HirExprKind::UpgradeWeak(_)
            | crate::HirExprKind::WeakDec(_)
            | crate::HirExprKind::LayoutQuery(_)
            | crate::HirExprKind::Cast(_)
            | crate::HirExprKind::TypeCheck(_)
            | crate::HirExprKind::Spawn(_)
            | crate::HirExprKind::AsyncBlock(_)
            | crate::HirExprKind::Await(_)
            | crate::HirExprKind::HandleIsDone(_)
            | crate::HirExprKind::HandleIsAlive(_)
            | crate::HirExprKind::AwaitTimeout(_)
            | crate::HirExprKind::CoroCreate(_)
            | crate::HirExprKind::JoinCreate(_)
            | crate::HirExprKind::Lambda(_)
            | crate::HirExprKind::FnValue(_)
            | crate::HirExprKind::Closure(_)
            | crate::HirExprKind::EnvCapture(_)
            | crate::HirExprKind::Prefetch(_)
            | crate::HirExprKind::Error => Self::of_operand(operand),
        }
    }
}

/// Whether `e` reads its value out of a slot some container owns, rather than
/// holding it directly.
///
/// Enumerated with no wildcard, and that is the point: this predicate is what
/// keeps a null guard on a refcount operand, so a new projection variant must
/// break the build rather than fall to the `false` arm and silently take the
/// guard away.
///
/// A slot is written by a memset before it is written by the program
/// (`zero_init`, `DataInit::Zeroed`), which is exactly how a non-nullable type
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
        | K::NewArray(_)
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
        | K::HandleIsDone(_)
        | K::HandleIsAlive(_)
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
    fn test_pointer_nullability_of_operand_with_reads_the_local_stamp() {
        let shared = crate::HirType::HeapShared(Box::new(crate::HirType::I32));
        let local = crate::HirExpr::new(
            crate::HirNodeId::new(0),
            axle_diagnostics::Span::dummy(),
            shared,
            crate::HirExprKind::Local(crate::LocalId::new(3)),
        );
        let proven = |_| Some(PointerNullability::NonNull);
        let unproven = |_| Some(PointerNullability::MaybeNull);
        assert_eq!(
            PointerNullability::of_operand_with(&local, proven),
            PointerNullability::NonNull
        );
        assert_eq!(
            PointerNullability::of_operand_with(&local, unproven),
            PointerNullability::MaybeNull
        );
        assert_eq!(
            PointerNullability::of_operand_with(&local, |_| None),
            PointerNullability::MaybeNull
        );
    }

    /// Without the peel, `p as Shared<Base>` answers from the cast's
    /// non-nullable type and drops the guard `p` needs.
    #[test]
    fn test_pointer_nullability_of_operand_with_peels_cast_to_read_the_local_stamp() {
        let base =
            crate::HirType::HeapShared(Box::new(crate::HirType::User(crate::TypeId::new(1))));
        let p = crate::HirExpr::new(
            crate::HirNodeId::new(0),
            axle_diagnostics::Span::dummy(),
            base.clone(),
            crate::HirExprKind::Local(crate::LocalId::new(3)),
        );
        let cast = crate::HirExpr::new(
            crate::HirNodeId::new(1),
            axle_diagnostics::Span::dummy(),
            base.clone(),
            crate::HirExprKind::Cast(crate::HirCastExpr {
                expr: Box::new(p),
                to: base,
                kind: crate::CastKind::Upcast,
                narrowing_fit: Default::default(),
                signedness: Default::default(),
            }),
        );
        assert_eq!(
            PointerNullability::of_operand_with(&cast, |_| Some(PointerNullability::MaybeNull)),
            PointerNullability::MaybeNull
        );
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
