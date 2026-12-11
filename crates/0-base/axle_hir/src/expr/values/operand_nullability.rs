//! Whether the pointer an operand expression yields may be null, read off
//! where the value comes from.
//!
//! The type alone cannot answer: a slot a container owns is zeroed before the
//! program writes it, so a non-nullable type read out of one can hold a null.
//! Every pass that builds a refcount node asks here, so the guard on the
//! increment and the one on the matching decrement cannot disagree.

use axle_hir_core::ids::{LocalId, ParamId};
use axle_hir_core::verdict::PointerNullability;

use crate::expr::{HirExpr, HirExprKind};

impl HirExpr {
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
    pub fn operand_nullability(&self) -> PointerNullability {
        match self.reads_out_of_a_container() {
            true => PointerNullability::MaybeNull,
            false => PointerNullability::of_direct_type(&self.ty),
        }
    }

    /// [`Self::operand_nullability`], but a local answers with its own
    /// [`crate::program::HirLocal::nullability`] (via `local`), since a local bound from
    /// a zeroed slot holds a null its type denies. `Cast` is peeled first, or an
    /// upcast would be proven non-null from the cast's type alone. An unknown
    /// local and a bare `Param` (its argument may be such a slot read) answer
    /// `MaybeNull`: a guard too many, never a fault.
    pub fn operand_nullability_with(
        &self,
        local: impl Fn(LocalId) -> Option<PointerNullability>,
    ) -> PointerNullability {
        self.binding_operand_nullability(local, |_| None)
    }

    /// [`Self::operand_nullability_with`], where a parameter also answers with its own
    /// [`crate::program::HirParameter::nullability`] (via `param`) — `NonNull` when every
    /// call site proved its argument.
    pub fn binding_operand_nullability(
        &self,
        local: impl Fn(LocalId) -> Option<PointerNullability>,
        param: impl Fn(ParamId) -> Option<PointerNullability>,
    ) -> PointerNullability {
        let mut peeled = self;
        while let HirExprKind::Cast(c) = &peeled.kind {
            peeled = &*c.expr;
        }
        match &peeled.kind {
            HirExprKind::Local(id) => match local(*id) {
                Some(PointerNullability::NonNull) => PointerNullability::of_direct_type(&self.ty),
                Some(PointerNullability::MaybeNull) | None => PointerNullability::MaybeNull,
            },
            HirExprKind::Param(id) => match param(*id) {
                Some(PointerNullability::NonNull) => PointerNullability::of_direct_type(&self.ty),
                Some(PointerNullability::MaybeNull) | None => PointerNullability::MaybeNull,
            },
            HirExprKind::IntLiteral(_)
            | HirExprKind::FloatLiteral(_)
            | HirExprKind::BoolLiteral(_)
            | HirExprKind::CharLiteral(_)
            | HirExprKind::StringLiteral(_)
            | HirExprKind::NullLiteral
            | HirExprKind::Global(_)
            | HirExprKind::Field(_)
            | HirExprKind::SafeField(_)
            | HirExprKind::Index(_)
            | HirExprKind::ArrayLen(_)
            | HirExprKind::ScopedPath { .. }
            | HirExprKind::EnumCtor { .. }
            | HirExprKind::SelfExpr
            | HirExprKind::ArithBinary(_)
            | HirExprKind::CmpBinary(_)
            | HirExprKind::LogicBinary(_)
            | HirExprKind::BitBinary(_)
            | HirExprKind::RangeBinary(_)
            | HirExprKind::StringConcat { .. }
            | HirExprKind::Unary(_)
            | HirExprKind::Call(_)
            | HirExprKind::StackAlloc(_)
            | HirExprKind::ArenaAlloc(_)
            | HirExprKind::HeapAlloc(_)
            | HirExprKind::SharedAlloc(_)
            | HirExprKind::NewArray(_)
            | HirExprKind::StructInit(_)
            | HirExprKind::ArrayInit(_)
            | HirExprKind::HeapArrayInit { .. }
            | HirExprKind::ArrayRepeat { .. }
            | HirExprKind::ArrayConcat { .. }
            | HirExprKind::TupleInit(_)
            | HirExprKind::TupleAccess { .. }
            | HirExprKind::Block(_)
            | HirExprKind::Ternary(_)
            | HirExprKind::Match(_)
            | HirExprKind::MatchType(_)
            | HirExprKind::NullCoalesce(_)
            | HirExprKind::Assign(_)
            | HirExprKind::Compound(_)
            | HirExprKind::IncDec(_)
            | HirExprKind::Deref(_)
            | HirExprKind::AddrOf(_)
            | HirExprKind::RefcountInc { .. }
            | HirExprKind::RefcountDec { .. }
            | HirExprKind::ShareOwned(_)
            | HirExprKind::TryUnwrapShared(_)
            | HirExprKind::Downgrade(_)
            | HirExprKind::UpgradeWeak(_)
            | HirExprKind::WeakDec(_)
            | HirExprKind::LayoutQuery(_)
            | HirExprKind::Cast(_)
            | HirExprKind::TypeCheck(_)
            | HirExprKind::Spawn(_)
            | HirExprKind::AsyncBlock(_)
            | HirExprKind::Await(_)
            | HirExprKind::HandleIsDone(_)
            | HirExprKind::HandleIsAlive(_)
            | HirExprKind::AwaitTimeout(_)
            | HirExprKind::CoroCreate(_)
            | HirExprKind::JoinCreate(_)
            | HirExprKind::Lambda(_)
            | HirExprKind::FnValue(_)
            | HirExprKind::Closure(_)
            | HirExprKind::EnvCapture(_)
            | HirExprKind::Prefetch(_)
            | HirExprKind::Error => self.operand_nullability(),
        }
    }

    /// Whether `self` reads its value out of a slot some container owns, rather than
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
    fn reads_out_of_a_container(&self) -> bool {
        match &self.kind {
            // The projections. `Deref` and `TupleAccess` read a slot as much as a
            // field does — a raw pointer into zeroed storage, a tuple element the
            // literal left to the memset.
            HirExprKind::Field(_)
            | HirExprKind::SafeField(_)
            | HirExprKind::Index(_)
            | HirExprKind::TupleAccess { .. }
            | HirExprKind::Deref(_) => true,

            // A cast changes how the value is read, never where it is read from.
            HirExprKind::Cast(c) => c.expr.reads_out_of_a_container(),

            // Everything else is a value this frame holds, produces, or names: a
            // literal, a binding, an allocation, an operator result, a call result,
            // a refcount transition. None of them passes through a slot a memset
            // could have zeroed first.
            HirExprKind::IntLiteral(_)
            | HirExprKind::FloatLiteral(_)
            | HirExprKind::BoolLiteral(_)
            | HirExprKind::CharLiteral(_)
            | HirExprKind::StringLiteral(_)
            | HirExprKind::NullLiteral
            | HirExprKind::Local(_)
            | HirExprKind::Param(_)
            | HirExprKind::Global(_)
            | HirExprKind::ArrayLen(_)
            | HirExprKind::ScopedPath { .. }
            | HirExprKind::EnumCtor { .. }
            | HirExprKind::SelfExpr
            | HirExprKind::ArithBinary(_)
            | HirExprKind::CmpBinary(_)
            | HirExprKind::LogicBinary(_)
            | HirExprKind::BitBinary(_)
            | HirExprKind::RangeBinary(_)
            | HirExprKind::StringConcat { .. }
            | HirExprKind::Unary(_)
            | HirExprKind::Call(_)
            | HirExprKind::StackAlloc(_)
            | HirExprKind::ArenaAlloc(_)
            | HirExprKind::HeapAlloc(_)
            | HirExprKind::SharedAlloc(_)
            | HirExprKind::NewArray(_)
            | HirExprKind::StructInit(_)
            | HirExprKind::ArrayInit(_)
            | HirExprKind::HeapArrayInit { .. }
            | HirExprKind::ArrayRepeat { .. }
            | HirExprKind::ArrayConcat { .. }
            | HirExprKind::TupleInit(_)
            | HirExprKind::Block(_)
            | HirExprKind::Ternary(_)
            | HirExprKind::Match(_)
            | HirExprKind::MatchType(_)
            | HirExprKind::NullCoalesce(_)
            | HirExprKind::Assign(_)
            | HirExprKind::Compound(_)
            | HirExprKind::IncDec(_)
            | HirExprKind::AddrOf(_)
            | HirExprKind::RefcountInc { .. }
            | HirExprKind::RefcountDec { .. }
            | HirExprKind::ShareOwned(_)
            | HirExprKind::TryUnwrapShared(_)
            | HirExprKind::Downgrade(_)
            | HirExprKind::UpgradeWeak(_)
            | HirExprKind::WeakDec(_)
            | HirExprKind::LayoutQuery(_)
            | HirExprKind::TypeCheck(_)
            | HirExprKind::Spawn(_)
            | HirExprKind::AsyncBlock(_)
            | HirExprKind::Await(_)
            | HirExprKind::HandleIsDone(_)
            | HirExprKind::HandleIsAlive(_)
            | HirExprKind::AwaitTimeout(_)
            | HirExprKind::CoroCreate(_)
            | HirExprKind::JoinCreate(_)
            | HirExprKind::Lambda(_)
            | HirExprKind::FnValue(_)
            | HirExprKind::Closure(_)
            | HirExprKind::EnvCapture(_)
            | HirExprKind::Prefetch(_)
            | HirExprKind::Error => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, TypeId};
    use axle_hir_core::ops::CastKind;
    use axle_hir_core::ty::HirType;

    use super::*;
    use crate::expr::HirCastExpr;

    #[test]
    fn test_operand_nullability_with_reads_the_local_stamp() {
        let shared = HirType::HeapShared(Box::new(HirType::I32));
        let local = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            shared,
            HirExprKind::Local(LocalId::new(3)),
        );
        let proven = |_| Some(PointerNullability::NonNull);
        let unproven = |_| Some(PointerNullability::MaybeNull);
        assert_eq!(
            local.operand_nullability_with(proven),
            PointerNullability::NonNull
        );
        assert_eq!(
            local.operand_nullability_with(unproven),
            PointerNullability::MaybeNull
        );
        assert_eq!(
            local.operand_nullability_with(|_| None),
            PointerNullability::MaybeNull
        );
    }

    /// Without the peel, `p as Shared<Base>` answers from the cast's
    /// non-nullable type and drops the guard `p` needs.
    #[test]
    fn test_operand_nullability_with_peels_cast_to_read_the_local_stamp() {
        let base = HirType::HeapShared(Box::new(HirType::User(TypeId::new(1))));
        let p = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            base.clone(),
            HirExprKind::Local(LocalId::new(3)),
        );
        let cast = HirExpr::new(
            HirNodeId::new(1),
            Span::dummy(),
            base.clone(),
            HirExprKind::Cast(HirCastExpr {
                expr: Box::new(p),
                to: base,
                kind: CastKind::Upcast,
                narrowing_fit: Default::default(),
                signedness: Default::default(),
            }),
        );
        assert_eq!(
            cast.operand_nullability_with(|_| Some(PointerNullability::MaybeNull)),
            PointerNullability::MaybeNull
        );
    }
}
