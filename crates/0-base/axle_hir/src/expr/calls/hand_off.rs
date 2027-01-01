//! Which expression kinds may let another task run before the enclosing
//! statement completes.
//!
//! Entry: any [`HirExprKind`]. Exit: `true` iff evaluating the node can launch,
//! resume or register a task. The classification is about the node, not its
//! subtree: a caller still descends into subexpressions.

use crate::expr::HirExprKind;

impl HirExprKind {
    /// Whether evaluating `self` may let another task run before the enclosing
    /// statement completes — a task launch (`Spawn`), a suspension
    /// (`Await`, `AwaitTimeout`), or a registration with the runtime scheduler
    /// (`CoroCreate`, `JoinCreate`).
    ///
    /// The one table of the task-launch and suspension forms that every guard
    /// which must not outlive a hand-off classifies by: the field-barrier scan,
    /// the conditional-fault guard-kill walk and the field-release writer
    /// summary. A form listed here hands off control in all of them, so the list
    /// is written once. A `Call` is not decided here: whether a callee parks or
    /// writes is a fact of the callee, which each guard reads on its own.
    ///
    /// Exhaustive, with no wildcard: a new expression kind is a compile error here
    /// until it is placed. A hand-off left out lets a stale guard through on every
    /// side — a field relation read as still true, an out-of-bounds access, a
    /// buffer released under a view another task still reads.
    pub fn hands_off_to_another_task(&self) -> bool {
        match self {
            HirExprKind::Spawn(_)
            | HirExprKind::Await(_)
            | HirExprKind::AwaitTimeout(_)
            | HirExprKind::CoroCreate(_)
            | HirExprKind::JoinCreate(_) => true,
            HirExprKind::Call(_)
            | HirExprKind::Assign(_)
            | HirExprKind::Compound(_)
            | HirExprKind::IncDec(_)
            | HirExprKind::IntLiteral(_)
            | HirExprKind::FloatLiteral(_)
            | HirExprKind::BoolLiteral(_)
            | HirExprKind::CharLiteral(_)
            | HirExprKind::StringLiteral(_)
            | HirExprKind::NullLiteral
            | HirExprKind::Local(_)
            | HirExprKind::Param(_)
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
            | HirExprKind::HandleIsDone(_)
            | HirExprKind::HandleIsAlive(_)
            | HirExprKind::FnValue(_)
            | HirExprKind::Closure(_)
            | HirExprKind::EnvCapture(_)
            | HirExprKind::Prefetch(_)
            | HirExprKind::Error => false,
        }
    }

    /// `true` when evaluating this kind hands control to code whose stores a
    /// walk of the enclosing body cannot see: another task
    /// ([`Self::hands_off_to_another_task`]), a function value or a closure.
    ///
    /// Taking an address runs nothing. Of a field, it is a store into that field
    /// ([`HirExpr::field_write`](crate::expr::HirExpr::field_write)); of a name, what
    /// matters is whether the pointer outlives it, which only the reader of that
    /// name can ask.
    pub fn runs_code_the_walk_cannot_follow(&self) -> bool {
        self.hands_off_to_another_task()
            || matches!(
                self,
                HirExprKind::Closure(_) | HirExprKind::FnValue(_) | HirExprKind::EnvCapture(_)
            )
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{FunctionId, HirNodeId, LocalId};
    use axle_hir_core::ty::HirType;

    use super::*;
    use crate::expr::{HirAwait, HirExpr};

    const NAME: LocalId = LocalId::new(4);
    const CALLEE: FunctionId = FunctionId::new(2);

    fn name() -> Box<HirExpr> {
        Box::new(HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I64,
            HirExprKind::Local(NAME),
        ))
    }

    /// An address is a value like another. Counted as unseen code, one `&n` anywhere would
    /// make its function a writer of every field of the program.
    #[test]
    fn test_runs_code_the_walk_cannot_follow_an_address_runs_nothing() {
        let address = HirExprKind::AddrOf(name());
        assert!(!address.runs_code_the_walk_cannot_follow());
        assert!(!HirExprKind::Deref(name()).runs_code_the_walk_cannot_follow());
        assert!(!address.hands_off_to_another_task());
    }

    /// A function value runs on this task, out of sight all the same.
    #[test]
    fn test_runs_code_the_walk_cannot_follow_a_function_value_hides_a_body() {
        let value = HirExprKind::FnValue(CALLEE);
        assert!(value.runs_code_the_walk_cannot_follow());
        assert!(!value.hands_off_to_another_task());
    }

    /// Whatever lets another task run is code the walk does not see.
    #[test]
    fn test_runs_code_the_walk_cannot_follow_holds_for_every_hand_off() {
        let wait = HirExprKind::Await(HirAwait {
            future: name(),
            unwind: Default::default(),
        });
        assert!(wait.hands_off_to_another_task());
        assert!(wait.runs_code_the_walk_cannot_follow());
    }
}
